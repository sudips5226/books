//! Editing text in PDFs: changed runs, untouched content, fonts.
//! Skipped when the PDFium library cannot be found (set `PDFIUM_DYNAMIC_LIB_PATH`).

use std::path::{Path, PathBuf};

use lopdf::{dictionary, Document, Object, Stream};
use pdf2word_core::edit::{
    annotation_texts, apply_edits, check_edits, compact, find_replace, find_text, find_text_progress, find_text_with, replace_matches_styled, spell_check, StyleFilter, outlined_text, page_text, replace_matches, text_items, Align, FindOptions, ImageChange, NewTextStyle, ParagraphFormat,
    AnnotKind, Script, StyleChange, StyledSpan, TextEdit, TextItem,
};

fn pdfium_available() -> bool {
    match pdf2word_core::load_pdfium(None) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("skipping: {e}");
            false
        }
    }
}

fn tmp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("pdf2word-edit-{}-{name}", std::process::id()))
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// A one-page PDF drawing `content` with Helvetica as /F1.
fn make_pdf(name: &str, content: &str, rotate: i64) -> PathBuf {
    make_pdf_with(name, content, rotate, &[])
}

/// Like [`make_pdf`], with form XObjects (name, content) that use /F1 too.
fn make_pdf_with(name: &str, content: &str, rotate: i64, forms: &[(&str, &str)]) -> PathBuf {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    });
    let mut xobjects = lopdf::Dictionary::new();
    for (n, c) in forms {
        let id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            },
            c.as_bytes().to_vec(),
        ));
        xobjects.set(n.as_bytes().to_vec(), id);
    }
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => content_id,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id }, "XObject" => xobjects },
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Rotate" => rotate,
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let path = tmp(name);
    doc.save(&path).unwrap();
    path
}

fn page_content(path: &Path) -> String {
    let doc = Document::load(path).unwrap();
    let id = *doc.get_pages().values().next().unwrap();
    String::from_utf8_lossy(&doc.get_page_content(id)).into_owned()
}

fn item<'a>(items: &'a [TextItem], text: &str) -> &'a TextItem {
    items.iter().find(|i| i.text.trim() == text).unwrap_or_else(|| panic!("no run {text:?} in {:?}", items.iter().map(|i| &i.text).collect::<Vec<_>>()))
}

fn texts(items: &[TextItem]) -> Vec<String> {
    items.iter().map(|i| i.text.trim().to_string()).collect()
}

const LINES: &str = "BT /F1 12 Tf 72 700 Td [(Hello)-600(world)] TJ /F1 10 Tf (, again) Tj 0 -20 Td /F1 12 Tf [(Second)-600(line)] TJ ET";

#[test]
fn replacing_a_word_keeps_the_rest_of_the_page() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("lines.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    assert_eq!(texts(&items), vec!["Hello world", ", again", "Second line"]);
    let hello = item(&items, "Hello world");
    let out = tmp("lines-replaced.pdf");
    let report = apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: hello.objects.clone(), text: "Hello there".into(), fit: false }], &out, None).unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);

    let after = text_items(&out, None, 0, None).unwrap();
    assert_eq!(texts(&after), vec!["Hello there", ", again", "Second line"]);
    // The unchanged start keeps its exact kerning; the other line is untouched.
    let content = page_content(&out);
    assert!(content.contains("[(Second)-600(line)] TJ"), "{content}");
    assert!(content.contains("<48656C6C6F> -600 <7468657265>"), "{content}");
    // The text after the run follows its new end: "there" is narrower than "world".
    let (before_again, after_again) = (item(&items, ", again"), item(&after, ", again"));
    let shift = (after_again.x - before_again.x) * 612.0;
    assert!(shift < -0.5 && shift > -2.5, "shift {shift}");
}

#[test]
fn deleting_text_leaves_the_rest_in_place() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("lines-del.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let out = tmp("lines-deleted.pdf");
    apply_edits(&input, None, &[TextEdit::Delete { page: 0, objects: item(&items, "Hello world").objects.clone() }], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    assert_eq!(texts(&after), vec![", again", "Second line"]);
    let moved = (item(&after, ", again").x - item(&items, ", again").x).abs() * 612.0;
    assert!(moved < 0.2, "the following text moved by {moved}pt");
}

#[test]
fn runs_of_single_glyphs_are_edited_as_one() {
    if !pdfium_available() {
        return;
    }
    // One object per glyph, as some producers write them.
    let input = make_pdf("glyphs.pdf", "BT /F1 12 Tf 1 0 0 1 72 600 Tm (A) Tj 1 0 0 1 80.004 600 Tm (B) Tj 1 0 0 1 88.008 600 Tm (C) Tj ET", 0);
    let items = text_items(&input, None, 0, None).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].objects.len(), 3);
    assert_eq!(items[0].text, "ABC");
    let out = tmp("glyphs-replaced.pdf");
    apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: items[0].objects.clone(), text: "ABCD".into(), fit: false }], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    assert_eq!(texts(&after), vec!["ABCD"]);
    assert!((after[0].x - items[0].x).abs() < 0.002);
}

#[test]
fn fit_condenses_longer_text() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("fit.pdf", "BT /F1 12 Tf 72 700 Td (Short) Tj ET", 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let text = "Shorter";
    let width = |fit: bool| {
        let out = tmp(&format!("fit-{fit}.pdf"));
        apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: items[0].objects.clone(), text: text.into(), fit }], &out, None).unwrap();
        let after = text_items(&out, None, 0, None).unwrap();
        assert_eq!(texts(&after), vec![text]);
        after[0].w * 612.0
    };
    let (natural, fitted, original) = (width(false), width(true), items[0].w * 612.0);
    assert!(natural > original * 1.25, "{natural} {original}");
    assert!((fitted - original).abs() < 1.5, "condensed to {fitted}, original {original}");
    // At most to half the width.
    let long = "A considerably longer replacement";
    let out = tmp("fit-long.pdf");
    apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: items[0].objects.clone(), text: long.into(), fit: true }], &out, None).unwrap();
    let w = text_items(&out, None, 0, None).unwrap()[0].w * 612.0;
    assert!(w > original * 1.5, "{w}");
}

#[test]
fn new_text_and_missing_glyphs_use_installed_fonts() {
    if !pdfium_available() {
        return;
    }
    if pdf2word_core::metrics::installed_families().is_empty() {
        eprintln!("skipping: no installed fonts");
        return;
    }
    let input = make_pdf("insert.pdf", LINES, 0);
    let out = tmp("insert-out.pdf");
    let insert = TextEdit::Insert {
        page: 0,
        x: 0.1,
        y: 0.1,
        text: "Inserted note".into(),
        size: 14.0,
        color: [200, 0, 0],
        style: NewTextStyle::default(),
    };
    apply_edits(&input, None, &[insert], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let note = item(&after, "Inserted note");
    assert!((note.x - 0.1).abs() < 0.01 && (note.y - 0.1).abs() < 0.02, "{note:?}");
    assert_eq!(note.color, [200, 0, 0]);
    assert!(texts(&after).contains(&"Hello world".to_string()));

    // The inserted font is embedded; it has only been used for these letters,
    // so a word made of them keeps it and other letters need another font.
    let out2 = tmp("insert-out2.pdf");
    let r = apply_edits(&out, None, &[TextEdit::Replace { page: 0, objects: note.objects.clone(), text: "Inserted tone".into(), fit: false }], &out2, None).unwrap();
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    let after2 = text_items(&out2, None, 0, None).unwrap();
    assert!(texts(&after2).contains(&"Inserted tone".to_string()), "{:?}", texts(&after2));

    // Helvetica has no Ω in its encoding: the letter comes from an installed font.
    let hello = item(&after2, "Hello world");
    let out3 = tmp("insert-out3.pdf");
    match apply_edits(&out2, None, &[TextEdit::Replace { page: 0, objects: hello.objects.clone(), text: "Hello Ωmega".into(), fit: false }], &out3, None) {
        Ok(r) => {
            assert!(!r.notes.is_empty());
            let t = texts(&text_items(&out3, None, 0, None).unwrap()).join(" ");
            assert!(t.contains("Hello") && t.contains("Ωmega"), "{t}");
        }
        Err(e) => assert!(e.to_string().contains("no installed font"), "{e}"),
    }
}

#[test]
fn text_on_rotated_pages_is_added_upright() {
    if !pdfium_available() || pdf2word_core::metrics::installed_families().is_empty() {
        return;
    }
    let input = make_pdf("rotated-page.pdf", LINES, 90);
    let out = tmp("rotated-page-out.pdf");
    let insert = TextEdit::Insert { page: 0, x: 0.1, y: 0.1, text: "Upright".into(), size: 20.0, color: [0, 0, 0], style: NewTextStyle::default() };
    apply_edits(&input, None, &[insert], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let it = item(&after, "Upright");
    // Wider than tall on the displayed (landscape) page, where it was put.
    assert!(it.w * 792.0 > it.h * 612.0 * 2.0, "{it:?}");
    assert!((it.x - 0.1).abs() < 0.01 && (it.y - 0.1).abs() < 0.03, "{it:?}");
}

#[test]
fn find_and_replace_then_convert() {
    if !pdfium_available() {
        return;
    }
    let out = tmp("report-edited.pdf");
    let (n, _) = find_replace(&fixture("report.pdf"), None, "Quarterly", "Annual", FindOptions::default(), &out, None).unwrap();
    assert!(n >= 2, "{n}");
    let items = text_items(&out, None, 0, None).unwrap();
    assert!(texts(&items).contains(&"Annual Business Report".to_string()), "{:?}", texts(&items));
    assert!(!texts(&items).iter().any(|t| t.contains("Quarterly")));
    // The corrected PDF converts like any other.
    let docx = tmp("report-edited.docx");
    let opts = pdf2word_core::ConvertOptions { ocr_mode: pdf2word_core::OcrMode::Never, ..Default::default() };
    pdf2word_core::convert(&out, &docx, &opts, None, &mut |_| {}).unwrap();
    let mut xml = String::new();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&docx).unwrap()).unwrap();
    std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml).unwrap();
    assert!(xml.contains("Annual"));
}

#[test]
fn right_to_left_text_is_edited() {
    if !pdfium_available() {
        return;
    }
    let input = fixture("rtl-office.pdf");
    let items = text_items(&input, None, 0, None).unwrap();
    let hebrew = items.iter().find(|i| i.rtl && i.text.chars().any(|c| ('\u{5d0}'..='\u{5ea}').contains(&c))).unwrap();
    let out = tmp("rtl.pdf");
    apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: hebrew.objects.clone(), text: "מסמך חדש".into(), fit: false }], &out, None).unwrap();
    let after = texts(&text_items(&out, None, 0, None).unwrap());
    assert!(after.contains(&"מסמך חדש".to_string()), "{after:?}");
    // Arabic needs shaping: it comes from an installed font when there is one.
    if pdf2word_core::metrics::installed_families().is_empty() {
        return;
    }
    let out2 = tmp("rtl-ar.pdf");
    let insert = TextEdit::Insert { page: 0, x: 0.1, y: 0.9, text: "مرحبا بالعالم".into(), size: 14.0, color: [0, 0, 0], style: NewTextStyle::default() };
    if apply_edits(&out, None, &[insert], &out2, None).is_ok() {
        let all = texts(&text_items(&out2, None, 0, None).unwrap()).join(" ");
        assert!(all.contains("مرحبا") && all.contains("بالعالم"), "{all}");
    }
}

/// Three lines of a paragraph (Helvetica 10, 14pt apart) and a line below it.
const PARA: &str = "BT /F1 10 Tf 72 700 Td (The quick brown fox jumps over the lazy dog and keeps) Tj 0 -14 Td (running through the long grass of the meadow until the) Tj 0 -14 Td (evening comes.) Tj 0 -40 Td (A following paragraph.) Tj ET";

#[test]
fn paragraphs_rewrap_and_push_text_down() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("para.pdf", PARA, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let para = pt.paragraphs.iter().find(|p| p.text.starts_with("The quick")).unwrap();
    assert_eq!(para.lines, 3);
    assert!(para.text.ends_with("evening comes."), "{}", para.text);
    let objects = para.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let text = format!("{} It was a very long day for everybody involved, and the fox was tired.", para.text);
    let out = tmp("para-out.pdf");
    apply_edits(&input, None, &[TextEdit::Paragraph { page: 0, objects, text: text.clone(), fit: false, push_down: true, flow: false, spans: Vec::new(), format: Default::default() }], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    let p2 = after.paragraphs.iter().find(|p| p.text.starts_with("The quick")).unwrap();
    assert!(p2.lines >= 4, "{} lines: {}", p2.lines, p2.text);
    assert_eq!(p2.text.split_whitespace().collect::<Vec<_>>(), text.split_whitespace().collect::<Vec<_>>());
    // The paragraph below moved down by the added lines.
    let below = |pt: &pdf2word_core::edit::PageText| pt.items.iter().find(|i| i.text == "A following paragraph.").unwrap().y * 792.0;
    let moved = below(&after) - below(&pt);
    assert!(moved > 10.0, "moved {moved}");
}

#[test]
fn runs_are_restyled_and_moved() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("style.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = item(&items, "Hello world");
    let second = item(&items, "Second line");
    let out = tmp("style-out.pdf");
    let change = StyleChange { bold: Some(true), size: Some(18.0), color: Some([200, 0, 0]), ..Default::default() };
    let edits = [
        TextEdit::Restyle { page: 0, objects: hello.objects.clone(), text: None, change, fit: false },
        TextEdit::Move { page: 0, objects: second.objects.clone(), dx: 0.1, dy: 0.05 },
    ];
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let h = item(&after, "Hello world");
    assert!(h.bold, "{h:?}");
    assert!((h.size - 18.0).abs() < 0.6, "{h:?}");
    assert_eq!(h.color, [200, 0, 0]);
    let s2 = item(&after, "Second line");
    assert!((s2.x - second.x - 0.1).abs() < 0.003 && (s2.y - second.y - 0.05).abs() < 0.003, "{s2:?} {second:?}");
    // Moving keeps the exact glyphs and spacing.
    assert!(page_content(&out).contains("<5365636F6E64> -600 <6C696E65>"), "{}", page_content(&out));
}

#[test]
fn text_inside_forms_is_edited_where_it_is_used() {
    if !pdfium_available() {
        return;
    }
    // The same form is drawn twice; only the first copy is edited.
    let content = "q 1 0 0 1 0 0 cm /X1 Do Q q 1 0 0 1 0 -100 cm /X1 Do Q";
    let input = make_pdf_with("form.pdf", content, 0, &[("X1", "BT /F1 12 Tf 72 700 Td (Inside a form) Tj ET")]);
    let items = text_items(&input, None, 0, None).unwrap();
    assert_eq!(texts(&items), vec!["Inside a form", "Inside a form"]);
    assert_eq!(items[0].objects[0].len(), 2, "{:?}", items[0].objects);
    let out = tmp("form-out.pdf");
    apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: items[0].objects.clone(), text: "Inside an edited form".into(), fit: false }], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    assert_eq!(texts(&after), vec!["Inside an edited form", "Inside a form"]);
    assert!((after[0].y - items[0].y).abs() < 0.002);
}

#[test]
fn find_and_replace_across_lines() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 10 Tf 72 700 Td (One morning the quick brown) Tj 0 -14 Td (fox found a new conver-) Tj 0 -14 Td (sation partner in the old barn.) Tj ET";
    let input = make_pdf("find.pdf", content, 0);
    let opts = FindOptions::default();
    let found = find_text(&input, None, "brown fox", opts, None).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].found, "brown fox");
    assert_eq!(find_text(&input, None, "conversation", opts, None).unwrap().len(), 1);
    assert_eq!(find_text(&input, None, "Quick", FindOptions { match_case: true, ..opts }, None).unwrap().len(), 0);
    assert_eq!(find_text(&input, None, "the", FindOptions { whole_word: true, ..opts }, None).unwrap().len(), 2);
    let out = tmp("find-out.pdf");
    replace_matches(&input, None, &found, "red cat", &out, None).unwrap();
    let all = texts(&text_items(&out, None, 0, None).unwrap()).join(" ");
    assert!(all.contains("quick red cat") && !all.contains("brown") && !all.contains("fox"), "{all}");
    let out2 = tmp("find-out2.pdf");
    let (n, _) = find_replace(&out, None, "conversation", "chat", opts, &out2, None).unwrap();
    assert_eq!(n, 1);
    let all = texts(&text_items(&out2, None, 0, None).unwrap()).join(" ");
    assert!(all.contains("new chat") && !all.contains("conver"), "{all}");
}

#[test]
fn edits_are_incremental_and_compact_removes_history() {
    if !pdfium_available() || pdf2word_core::metrics::installed_families().is_empty() {
        return;
    }
    let input = make_pdf("inc.pdf", LINES, 0);
    let out = tmp("inc-out.pdf");
    let insert = TextEdit::Insert { page: 0, x: 0.2, y: 0.3, text: "Subset me".into(), size: 12.0, color: [0, 0, 0], style: NewTextStyle::default() };
    apply_edits(&input, None, &[insert], &out, None).unwrap();
    let (a, b) = (std::fs::read(&input).unwrap(), std::fs::read(&out).unwrap());
    assert!(b.len() > a.len() && b.starts_with(&a), "not an incremental update");
    // Only the used glyphs of the installed font are embedded.
    let doc = Document::load(&out).unwrap();
    let biggest = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.has(b"Length1") || s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"CIDFontType0C"))
        .map(|s| s.decompressed_content().map(|c| c.len()).unwrap_or(s.content.len()))
        .max()
        .unwrap_or(0);
    assert!(biggest > 0 && biggest < 60_000, "embedded font program of {biggest} bytes");
    let out2 = tmp("inc-compact.pdf");
    compact(&out, None, &out2, None).unwrap();
    let after = texts(&text_items(&out2, None, 0, None).unwrap());
    assert!(after.contains(&"Subset me".to_string()), "{after:?}");
    assert!(std::fs::metadata(&out2).unwrap().len() < b.len() as u64);
}

/// A page whose text is drawn as outlines of an installed font's glyphs.
fn outlined_pdf(name: &str) -> Option<PathBuf> {
    let font = ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf", "C:\\Windows\\Fonts\\arial.ttf", "/Library/Fonts/Arial.ttf"]
        .iter()
        .find_map(|p| std::fs::read(p).ok())?;
    let face = ttf_parser::Face::parse(&font, 0).ok()?;
    struct Pen<'a>(&'a mut String, f32, f32, f32);
    impl ttf_parser::OutlineBuilder for Pen<'_> {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push_str(&format!("{:.2} {:.2} m ", self.2 + x * self.1, self.3 + y * self.1));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.push_str(&format!("{:.2} {:.2} l ", self.2 + x * self.1, self.3 + y * self.1));
        }
        fn quad_to(&mut self, _: f32, _: f32, x: f32, y: f32) {
            self.line_to(x, y);
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, x: f32, y: f32) {
            self.line_to(x, y);
        }
        fn close(&mut self) {
            self.0.push_str("h ");
        }
    }
    let mut c = String::from("0 0 0 rg\n");
    let s = 24.0 / face.units_per_em() as f32;
    let mut x = 72.0;
    for ch in "Outlined words".chars() {
        let g = face.glyph_index(ch)?;
        face.outline_glyph(g, &mut Pen(&mut c, s, x, 700.0));
        c.push_str("f\n");
        x += face.glyph_hor_advance(g)? as f32 * s;
    }
    c.push_str("BT /F1 12 Tf 72 600 Td (Real text) Tj ET");
    Some(make_pdf(name, &c, 0))
}

#[test]
fn outlined_text_is_recognised_and_replaced() {
    if !pdfium_available() {
        return;
    }
    if pdf2word_core::scan::available_languages(None).iter().all(|l| l != "eng") || pdf2word_core::metrics::installed_families().is_empty() {
        eprintln!("skipping: needs Tesseract English data and installed fonts");
        return;
    }
    let Some(input) = outlined_pdf("outlined.pdf") else { return };
    let pt = page_text(&input, None, 0, None).unwrap();
    assert!(pt.outlined_shapes >= 10, "{}", pt.outlined_shapes);
    assert_eq!(texts(&pt.items), vec!["Real text"]);
    let found = outlined_text(&input, None, 0, "auto", None).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let o = &found[0];
    assert_eq!(o.text, "Outlined words");
    assert!(o.outlined && (o.size - 24.0).abs() < 4.0, "{o:?}");
    let out = tmp("outlined-out.pdf");
    let edit = TextEdit::Outlined {
        page: 0,
        x: o.x,
        y: o.y,
        w: o.w,
        h: o.h,
        baseline: o.baseline,
        text: "Real words now".into(),
        size: o.size,
        color: o.color,
        style: NewTextStyle::default(),
        fit: true,
    };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    assert!(texts(&after.items).contains(&"Real words now".to_string()), "{:?}", texts(&after.items));
    assert_eq!(after.outlined_shapes, 0, "the outlines are removed");
}

/// A page using a fully embedded TrueType font (WinAnsi) that draws only "Hello".
fn embedded_font_pdf(name: &str) -> Option<PathBuf> {
    let data = ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"]
        .iter()
        .find_map(|p| std::fs::read(p).ok())?;
    let face = ttf_parser::Face::parse(&data, 0).ok()?;
    let upem = face.units_per_em() as f32;
    let widths: Vec<Object> = (32u8..=126)
        .map(|c| {
            let g = face.glyph_index(c as char);
            Object::Integer(g.and_then(|g| face.glyph_hor_advance(g)).map(|a| (a as f32 * 1000.0 / upem).round() as i64).unwrap_or(0))
        })
        .collect();
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let file_id = doc.add_object(Stream::new(dictionary! { "Length1" => data.len() as i64 }, data.clone()));
    let fd_id = doc.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => "Embedded", "Flags" => 32, "FontBBox" => vec![0.into(), (-200).into(), 1000.into(), 900.into()],
        "ItalicAngle" => 0, "Ascent" => 800, "Descent" => -200, "CapHeight" => 700, "StemV" => 80, "FontFile2" => file_id,
    });
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Embedded", "Encoding" => "WinAnsiEncoding",
        "FirstChar" => 32, "LastChar" => 126, "Widths" => widths, "FontDescriptor" => fd_id,
    });
    let content_id = doc.add_object(Stream::new(dictionary! {}, b"BT /F1 14 Tf 72 700 Td (Hello) Tj ET".to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let path = tmp(name);
    doc.save(&path).ok()?;
    Some(path)
}

#[test]
fn letters_of_an_embedded_font_program_are_used() {
    if !pdfium_available() {
        return;
    }
    let Some(input) = embedded_font_pdf("embedded-font.pdf") else { return };
    let items = text_items(&input, None, 0, None).unwrap();
    let out = tmp("embedded-font-out.pdf");
    // None of these letters is drawn anywhere, but the font file has them.
    let r = apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: items[0].objects.clone(), text: "Jump quickly!".into(), fit: false }], &out, None).unwrap();
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    assert_eq!(texts(&text_items(&out, None, 0, None).unwrap()), vec!["Jump quickly!"]);
    // No other font was added.
    let doc = Document::load(&out).unwrap();
    assert!(!doc.objects.values().any(|o| o.as_dict().is_ok_and(|d| d.has(b"P2WFont"))));
}

/// A page with `content` and an image /Im1 (`w`×`h` pixels, white) next to Helvetica /F1.
fn make_pdf_with_image(name: &str, content: &str, w: u32, h: u32) -> PathBuf {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let img_id = doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 },
        vec![255u8; (w * h * 3) as usize],
    ));
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id }, "XObject" => dictionary! { "Im1" => img_id } },
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let path = tmp(name);
    doc.save(&path).unwrap();
    path
}

/// The pixel of the page's first picture at (fx, fy), fractions from its top-left.
fn picture_pixel(path: &Path, fx: f32, fy: f32) -> [u8; 3] {
    use pdfium_render::prelude::PdfPageObjectsCommon;
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(path, None).unwrap();
    let page = doc.pages().get(0).unwrap();
    for o in page.objects().iter() {
        if let Some(img) = o.as_image_object() {
            let raw = img.get_raw_image().unwrap().to_rgb8();
            let x = ((raw.width() as f32 * fx) as u32).min(raw.width() - 1);
            let y = ((raw.height() as f32 * fy) as u32).min(raw.height() - 1);
            return raw.get_pixel(x, y).0;
        }
    }
    panic!("no picture");
}

#[test]
fn redaction_removes_text_and_pixels_for_good() {
    if !pdfium_available() {
        return;
    }
    let content = format!("{LINES} q 100 0 0 100 300 500 cm /Im1 Do Q");
    let input = make_pdf_with_image("redact.pdf", &content, 20, 20);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = item(&items, "Hello world");
    // A box over "world" and the left half of the picture.
    let (wx, wy) = (hello.x + hello.w * 0.55, hello.y - 0.002);
    let edits = [
        TextEdit::Redact { page: 0, x: wx, y: wy, w: hello.x + hello.w - wx + 0.002, h: hello.h + 0.004, fill: None },
        TextEdit::Redact { page: 0, x: 300.0 / 612.0, y: (792.0 - 600.0) / 792.0, w: 50.0 / 612.0, h: 100.0 / 792.0, fill: Some([0, 0, 0]) },
    ];
    let out = tmp("redact-out.pdf");
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let after = texts(&text_items(&out, None, 0, None).unwrap());
    assert!(after.iter().any(|t| t.starts_with("Hello")) && !after.iter().any(|t| t.contains("world")), "{after:?}");
    assert!(after.contains(&"Second line".to_string()) && after.contains(&", again".to_string()), "{after:?}");
    // The following text keeps its place: the removed glyphs left their space.
    let again = |p: &Path| item(&text_items(p, None, 0, None).unwrap(), ", again").x;
    assert!((again(&out) - again(&input)).abs() < 0.001);
    assert_eq!(picture_pixel(&out, 0.25, 0.5), [0, 0, 0]);
    assert_eq!(picture_pixel(&out, 0.75, 0.5), [255, 255, 255]);
    // Compacted, the removed text is not in the file at all.
    let out2 = tmp("redact-compact.pdf");
    compact(&out, None, &out2, None).unwrap();
    let doc = Document::load(&out2).unwrap();
    let all: Vec<u8> = doc.objects.values().filter_map(|o| o.as_stream().ok()).flat_map(|s| s.decompressed_content().unwrap_or_default()).collect();
    let hay = String::from_utf8_lossy(&all);
    assert!(!hay.contains("world") && !hay.contains("776F726C64"), "redacted text still in the file");
}

#[test]
fn search_matches_are_redacted() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 10 Tf 72 700 Td (Account number 1234-5678 belongs to) Tj 0 -14 Td (the customer named John Smith.) Tj ET";
    let input = make_pdf("redact-find.pdf", content, 0);
    let found = find_text(&input, None, "1234-5678", FindOptions::default(), None).unwrap();
    assert_eq!(found.len(), 1);
    let out = tmp("redact-find-out.pdf");
    pdf2word_core::edit::redact_matches(&input, None, &found, None, &out, None).unwrap();
    let all = texts(&text_items(&out, None, 0, None).unwrap()).join(" ");
    assert!(!all.contains("1234") && all.contains("Account number") && all.contains("belongs to"), "{all}");
}

#[test]
fn pictures_are_moved_replaced_deleted_and_added() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf_with_image("pics.pdf", "q 100 0 0 50 300 500 cm /Im1 Do Q", 20, 10);
    let pt = page_text(&input, None, 0, None).unwrap();
    assert_eq!(pt.images.len(), 1);
    let im = &pt.images[0];
    assert!((im.x - 300.0 / 612.0).abs() < 0.001 && (im.w - 100.0 / 612.0).abs() < 0.001, "{im:?}");

    // Move and enlarge.
    let out = tmp("pics-place.pdf");
    let change = ImageChange::Place { x: 0.1, y: 0.1, w: 0.4, h: 0.1 };
    apply_edits(&input, None, &[TextEdit::Image { page: 0, path: im.path.clone(), change }], &out, None).unwrap();
    let moved = &page_text(&out, None, 0, None).unwrap().images[0];
    assert!((moved.x - 0.1).abs() < 0.002 && (moved.w - 0.4).abs() < 0.002 && (moved.h - 0.1).abs() < 0.002, "{moved:?}");

    // Replace with a red PNG (square: fitted into the 2:1 box).
    let png = tmp("red.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0])).save(&png).unwrap();
    let out2 = tmp("pics-replace.pdf");
    apply_edits(&input, None, &[TextEdit::Image { page: 0, path: im.path.clone(), change: ImageChange::Replace { file: png.clone() } }], &out2, None).unwrap();
    let r = &page_text(&out2, None, 0, None).unwrap().images[0];
    assert!((r.h - im.h).abs() < 0.002 && r.w < im.w * 0.6, "{r:?}");
    assert_eq!(picture_pixel(&out2, 0.5, 0.5), [255, 0, 0]);

    // Delete, and add one.
    let out3 = tmp("pics-delete.pdf");
    let edits = [
        TextEdit::Image { page: 0, path: im.path.clone(), change: ImageChange::Delete },
        TextEdit::InsertImage { page: 0, x: 0.5, y: 0.5, w: 0.2, h: 0.2, file: png },
    ];
    apply_edits(&input, None, &edits, &out3, None).unwrap();
    let imgs = page_text(&out3, None, 0, None).unwrap().images;
    assert_eq!(imgs.len(), 1);
    assert!((imgs[0].x - 0.5).abs() < 0.002 && (imgs[0].w - 0.2).abs() < 0.002, "{:?}", imgs[0]);
}

#[test]
fn table_cells_are_found_and_edited_inside_their_box() {
    if !pdfium_available() {
        return;
    }
    let input = fixture("tables.pdf");
    let pt = page_text(&input, None, 0, None).unwrap();
    assert!(!pt.tables.is_empty(), "no tables found");
    let t = &pt.tables[0];
    assert!(t.rows >= 2 && t.cols >= 2, "{} x {}", t.rows, t.cols);
    let cell = t.cells.iter().find(|c| c.row > 0 && !c.text.trim().is_empty()).expect("a cell with text");
    let objects: Vec<_> = cell.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let others: Vec<String> = t.cells.iter().filter(|c| c.row != cell.row || c.col != cell.col).map(|c| c.text.clone()).filter(|s| !s.is_empty()).collect();
    let new = format!("{} and some more words that need another line", cell.text.replace('\n', " "));
    let out = tmp("cell.pdf");
    let edit = TextEdit::Cell { page: 0, x: cell.x, y: cell.y, w: cell.w, h: cell.h, objects, text: new.clone(), fit: true };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    // The new text is inside the cell's box.
    let inside: Vec<&TextItem> = after
        .items
        .iter()
        .filter(|i| {
            let (cx, cy) = (i.x + i.w / 2.0, i.y + i.h / 2.0);
            cx >= cell.x && cx <= cell.x + cell.w && cy >= cell.y && cy <= cell.y + cell.h
        })
        .collect();
    let joined = inside.iter().map(|i| i.text.trim()).collect::<Vec<_>>().join(" ");
    assert_eq!(joined.split_whitespace().collect::<Vec<_>>(), new.split_whitespace().collect::<Vec<_>>());
    for i in &inside {
        assert!(i.x >= cell.x - 0.002 && i.x + i.w <= cell.x + cell.w + 0.002, "{:?} leaves the cell", i.text);
    }
    // The other cells keep their text.
    let all: String = after.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>().join(" ");
    for o in others.iter().take(6) {
        for w in o.split_whitespace() {
            assert!(all.contains(w), "{w:?} lost");
        }
    }
}

/// A page with two columns of numbered lines (one paragraph per column).
fn columns_pdf(name: &str, lines: usize) -> PathBuf {
    let mut c = String::new();
    for col in 0..2 {
        for i in 0..lines {
            let y = 720 - i * 14;
            let x = 72 + col * 260;
            c.push_str(&format!("BT /F1 10 Tf {x} {y} Td (c{col}l{i:02} alpha beta gamma delta eps) Tj ET\n"));
        }
    }
    make_pdf(name, &c, 0)
}

#[test]
fn text_flows_into_the_next_column_and_a_new_page() {
    if !pdfium_available() {
        return;
    }
    let input = columns_pdf("flow.pdf", 40);
    let pt = page_text(&input, None, 0, None).unwrap();
    let first = pt.paragraphs.iter().position(|p| p.text.starts_with("c0l00")).expect("first column paragraph");
    let p = &pt.paragraphs[first];
    assert_eq!(p.lines, 40);
    let objects: Vec<_> = p.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let extra = "added words ".repeat(40);
    let text = format!("{} {}", p.text, extra.trim());
    let out = tmp("flow-out.pdf");
    let report = apply_edits(&input, None, &[TextEdit::Paragraph { page: 0, objects, text, fit: false, push_down: true, flow: true, spans: Vec::new(), format: Default::default() }], &out, None).unwrap();
    assert!(!report.notes.is_empty());
    assert_eq!(pdf2word_core::inspect(&out, None, None).unwrap().pages, 2, "a page is added for the text that no longer fits");
    let words = |page: usize| -> Vec<String> {
        let pt = page_text(&out, None, page, None).unwrap();
        let mut items = pt.items.clone();
        // Reading order: column by column, top to bottom.
        let key = |i: &TextItem| ((i.x > 0.4) as u8, (i.baseline * 1000.0).round() as i64, (i.x * 1000.0).round() as i64);
        items.sort_by_key(key);
        items.iter().flat_map(|i| i.text.split_whitespace().map(str::to_string).collect::<Vec<_>>()).collect()
    };
    let all: Vec<String> = words(0).into_iter().chain(words(1)).collect();
    // Every original line and the added words are still there, in order.
    let mut expect: Vec<String> = Vec::new();
    for i in 0..40 {
        expect.extend(format!("c0l{i:02} alpha beta gamma delta eps").split_whitespace().map(str::to_string));
    }
    expect.extend(extra.split_whitespace().map(str::to_string));
    for i in 0..40 {
        expect.extend(format!("c1l{i:02} alpha beta gamma delta eps").split_whitespace().map(str::to_string));
    }
    assert_eq!(all, expect);
    // The last lines of the second column moved to the new page.
    assert!(words(1).iter().any(|w| w == "c1l39"));
    assert!(!words(0).iter().any(|w| w == "c1l39"));
}

/// Lines of `n` numbered words-lines starting at baseline `y`, 14 pt apart.
fn numbered_lines(tag: &str, n: usize, y: usize) -> String {
    (0..n).map(|i| format!("BT /F1 10 Tf 72 {} Td ({tag}{i:02} alpha beta gamma delta eps) Tj ET\n", y - i * 14)).collect()
}

/// The words of a page in reading order (one column, top to bottom).
fn column_words(path: &Path, page: usize) -> Vec<String> {
    let pt = page_text(path, None, page, None).unwrap();
    let mut items = pt.items.clone();
    items.sort_by_key(|i| ((i.baseline * 1000.0).round() as i64, (i.x * 1000.0).round() as i64));
    items.iter().flat_map(|i| i.text.split_whitespace().map(str::to_string).collect::<Vec<_>>()).collect()
}

#[test]
fn flowing_text_goes_around_pictures() {
    if !pdfium_available() {
        return;
    }
    // A paragraph, a picture below it, and text below the picture that
    // reaches the bottom of the page.
    let content = format!("{}q 300 0 0 100 72 470 cm /Im1 Do Q\n{}", numbered_lines("p", 10, 720), numbered_lines("t", 26, 450));
    let input = make_pdf_with_image("flow-pic.pdf", &content, 6, 2);
    let pt = page_text(&input, None, 0, None).unwrap();
    let p = pt.paragraphs.iter().find(|p| p.text.starts_with("p00")).expect("paragraph");
    let objects: Vec<_> = p.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let extra = "added words ".repeat(24);
    let text = format!("{} {}", p.text, extra.trim());
    let out = tmp("flow-pic-out.pdf");
    let format = ParagraphFormat { align: Some(Align::Left), ..Default::default() };
    apply_edits(&input, None, &[TextEdit::Paragraph { page: 0, objects, text, fit: false, push_down: true, flow: true, spans: Vec::new(), format }], &out, None).unwrap();
    assert_eq!(pdf2word_core::inspect(&out, None, None).unwrap().pages, 2, "the text at the bottom moves to a new page");
    // No text covers the picture (72..372 x 470..570 in PDF points).
    let after = page_text(&out, None, 0, None).unwrap();
    let (pl, pr, pt_, pb) = (72.0 / 612.0, 372.0 / 612.0, (792.0 - 570.0) / 792.0, (792.0 - 470.0) / 792.0);
    for i in &after.items {
        let hit = i.x < pr - 0.002 && i.x + i.w > pl + 0.002 && i.y < pb - 0.002 && i.y + i.h > pt_ + 0.002;
        assert!(!hit, "{:?} is drawn over the picture", i.text);
    }
    // The picture is still there, where it was.
    let im = &after.images[0];
    assert!((im.x - pl).abs() < 0.002 && (im.y - pt_).abs() < 0.002, "{im:?}");
    // Every word is still there, in order.
    let mut expect: Vec<String> = Vec::new();
    for i in 0..10 {
        expect.extend(format!("p{i:02} alpha beta gamma delta eps").split_whitespace().map(str::to_string));
    }
    expect.extend(extra.split_whitespace().map(str::to_string));
    for i in 0..26 {
        expect.extend(format!("t{i:02} alpha beta gamma delta eps").split_whitespace().map(str::to_string));
    }
    let all: Vec<String> = column_words(&out, 0).into_iter().chain(column_words(&out, 1)).collect();
    assert_eq!(all, expect);
    assert!(column_words(&out, 1).iter().any(|w| w == "t25"));
    // The text below the picture keeps its distance to the text above it
    // (it does not keep the picture's height as well).
    let bottom_of_added = after.items.iter().filter(|i| i.text.contains("added") || i.text.contains("words")).map(|i| (i.y + i.h) * after.height).fold(0.0f32, f32::max);
    let t00 = after.items.iter().find(|i| i.text.starts_with("t00")).map(|i| i.y * after.height).unwrap();
    assert!(t00 > bottom_of_added && t00 - bottom_of_added < 40.0, "added text ends at {bottom_of_added}, t00 starts at {t00}");
}

#[test]
fn tables_stay_in_place_while_text_flows_around_them() {
    if !pdfium_available() {
        return;
    }
    // A paragraph, a ruled 3 x 2 table, and text below it down to the footer band.
    let mut grid = String::from("0.5 w\n");
    for y in [570, 550, 530, 510] {
        grid.push_str(&format!("72 {y} m 372 {y} l S\n"));
    }
    for x in [72, 222, 372] {
        grid.push_str(&format!("{x} 510 m {x} 570 l S\n"));
    }
    for (r, y) in [556, 536, 516].iter().enumerate() {
        for (c, x) in [78, 228].iter().enumerate() {
            grid.push_str(&format!("BT /F1 10 Tf {x} {y} Td (cell{r}{c}) Tj ET\n"));
        }
    }
    let content = format!("{}{grid}{}", numbered_lines("p", 10, 720), numbered_lines("t", 30, 480));
    let input = make_pdf("flow-table.pdf", &content, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let cells_before: Vec<(String, f32, f32)> = pt.items.iter().filter(|i| i.text.starts_with("cell")).map(|i| (i.text.clone(), i.x, i.y)).collect();
    assert_eq!(cells_before.len(), 6);
    let p = pt.paragraphs.iter().find(|p| p.text.starts_with("p00")).expect("paragraph");
    let objects: Vec<_> = p.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let extra = "added words ".repeat(12);
    let text = format!("{} {}", p.text, extra.trim());
    let out = tmp("flow-table-out.pdf");
    let format = ParagraphFormat { align: Some(Align::Left), ..Default::default() };
    apply_edits(&input, None, &[TextEdit::Paragraph { page: 0, objects, text, fit: false, push_down: true, flow: true, spans: Vec::new(), format }], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    // The cells keep their text and place.
    let cells_after: Vec<(String, f32, f32)> = after.items.iter().filter(|i| i.text.starts_with("cell")).map(|i| (i.text.clone(), i.x, i.y)).collect();
    assert_eq!(cells_after.len(), 6, "{cells_after:?}");
    for (b, a) in cells_before.iter().zip(&cells_after) {
        assert!(b.0 == a.0 && (b.1 - a.1).abs() < 0.002 && (b.2 - a.2).abs() < 0.002, "{b:?} moved to {a:?}");
    }
    // Nothing else is drawn over the table (72..372 x 510..570).
    let (tl, tr, tt, tb) = (72.0 / 612.0, 372.0 / 612.0, (792.0 - 570.0) / 792.0, (792.0 - 510.0) / 792.0);
    for i in after.items.iter().filter(|i| !i.text.starts_with("cell")) {
        let hit = i.x < tr - 0.002 && i.x + i.w > tl + 0.002 && i.y < tb - 0.002 && i.y + i.h > tt + 0.002;
        assert!(!hit, "{:?} is drawn over the table", i.text);
    }
    // The other words are all there, in order, on the two pages.
    let mut expect: Vec<String> = Vec::new();
    for i in 0..10 {
        expect.extend(format!("p{i:02} alpha beta gamma delta eps").split_whitespace().map(str::to_string));
    }
    expect.extend(extra.split_whitespace().map(str::to_string));
    for i in 0..30 {
        expect.extend(format!("t{i:02} alpha beta gamma delta eps").split_whitespace().map(str::to_string));
    }
    let all: Vec<String> = column_words(&out, 0).into_iter().chain(column_words(&out, 1)).filter(|w| !w.starts_with("cell")).collect();
    assert_eq!(all, expect);
}

#[test]
fn text_below_moves_up_when_a_paragraph_gets_shorter() {
    if !pdfium_available() {
        return;
    }
    let content = format!("{}{}", numbered_lines("p", 10, 720), numbered_lines("t", 5, 570));
    let input = make_pdf("shorter.pdf", &content, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let p = pt.paragraphs.iter().find(|p| p.text.starts_with("p00")).expect("paragraph");
    let objects: Vec<_> = p.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let top_of = |pt: &pdf2word_core::edit::PageText, w: &str| pt.items.iter().find(|i| i.text.starts_with(w)).map(|i| i.baseline * pt.height).unwrap();
    let before = top_of(&pt, "t00");
    let p_before = top_of(&pt, "p00");
    for (push, moved) in [(true, true), (false, false)] {
        let out = tmp(&format!("shorter-{push}.pdf"));
        let edit = TextEdit::Paragraph { page: 0, objects: objects.clone(), text: "p00 short now".into(), fit: false, push_down: push, flow: false, spans: Vec::new(), format: Default::default() };
        apply_edits(&input, None, &[edit], &out, None).unwrap();
        let after = page_text(&out, None, 0, None).unwrap();
        let t = top_of(&after, "t00");
        if moved {
            // Nine lines fewer: the text below moves up by nine lines, keeping its distance.
            assert!((before - t - 9.0 * 14.0).abs() < 1.5, "t00 moved from {before} to {t}");
            assert!((top_of(&after, "t04") - t - 4.0 * 14.0).abs() < 0.5);
            assert!((t - top_of(&after, "p00") - (before - p_before - 9.0 * 14.0)).abs() < 1.5);
        } else {
            assert!((before - t).abs() < 0.5, "without push-down the text stays: {before} -> {t}");
        }
    }
}

fn para_objects(pt: &pdf2word_core::edit::PageText, start: &str) -> Vec<Vec<usize>> {
    let para = pt.paragraphs.iter().find(|p| p.text.starts_with(start)).unwrap_or_else(|| panic!("no paragraph {start:?}"));
    para.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect()
}

/// Right edges (points) of the lines of the paragraph starting with `start`.
fn line_rights(pt: &pdf2word_core::edit::PageText, start: &str) -> Vec<f32> {
    let para = pt.paragraphs.iter().find(|p| p.text.starts_with(start)).unwrap();
    let mut lines: Vec<(f32, f32)> = Vec::new();
    for i in &para.items {
        let it = &pt.items[*i];
        let r = (it.x + it.w) * pt.width;
        match lines.iter_mut().find(|l| (l.0 - it.baseline).abs() < 0.002) {
            Some(l) => l.1 = l.1.max(r),
            None => lines.push((it.baseline, r)),
        }
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines.into_iter().map(|l| l.1).collect()
}

#[test]
fn justified_paragraphs_are_composed_and_hyphenated() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("just.pdf", PARA, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let objects = para_objects(&pt, "The quick");
    let text = "The quick brown fox jumps over the lazy dog and keeps running through the extraordinarily long grass of the meadow until the evening comes, unquestionably exhausted.".to_string();
    let format = ParagraphFormat { align: Some(Align::Justify), hyphenate: Some(true), ..Default::default() };
    let out = tmp("just-out.pdf");
    let edit = TextEdit::Paragraph { page: 0, objects, text: text.clone(), fit: false, push_down: true, flow: false, spans: Vec::new(), format };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    let rights = line_rights(&after, "The quick");
    assert!(rights.len() >= 3, "{rights:?}");
    // Every line but the last ends at the same right edge.
    let full = &rights[..rights.len() - 1];
    let max = full.iter().cloned().fold(0.0f32, f32::max);
    assert!(full.iter().all(|r| (max - r).abs() < 1.5), "justified lines end at {rights:?}");
    assert!(rights.last().unwrap() < &(max - 5.0), "the last line is not stretched: {rights:?}");
    // The words are all there (a hyphenated word is joined again).
    let p2 = after.paragraphs.iter().find(|p| p.text.starts_with("The quick")).unwrap();
    assert_eq!(p2.text.replace("- ", "").split_whitespace().collect::<Vec<_>>(), text.split_whitespace().collect::<Vec<_>>(), "{}", p2.text);
}

#[test]
fn paragraph_spans_and_formatting() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("spans.pdf", PARA, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let objects = para_objects(&pt, "The quick");
    let text = "The quick brown fox jumps over the lazy dog. E=mc2 is famous.".to_string();
    let at = |w: &str| text.find(w).unwrap();
    let spans = vec![
        StyledSpan { start: at("brown"), end: at("brown") + 5, change: StyleChange { bold: Some(true), color: Some([200, 0, 0]), ..Default::default() } },
        StyledSpan { start: at("lazy"), end: at("lazy") + 8, change: StyleChange { underline: Some(true), ..Default::default() } },
        StyledSpan { start: at("mc2") + 2, end: at("mc2") + 3, change: StyleChange { script: Some(Script::Super), ..Default::default() } },
        StyledSpan { start: at("famous"), end: at("famous") + 6, change: StyleChange { size: Some(14.0), letter_spacing: Some(0.1), ..Default::default() } },
    ];
    let format = ParagraphFormat { list: Some("•".into()), line_spacing: Some(1.6), space_before: Some(6.0), ..Default::default() };
    let out = tmp("spans-out.pdf");
    let edit = TextEdit::Paragraph { page: 0, objects, text: text.clone(), fit: false, push_down: true, flow: false, spans, format };
    let report = apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    let brown = after.items.iter().find(|i| i.text.trim() == "brown").unwrap_or_else(|| panic!("{:?}", texts(&after.items)));
    assert!(brown.bold && brown.color == [200, 0, 0], "{brown:?} {:?}", report.notes);
    let two = after.items.iter().find(|i| i.text.trim() == "2").unwrap();
    let mc = after.items.iter().find(|i| i.text.contains("mc")).unwrap();
    assert!(two.size < mc.size * 0.8 && two.baseline < mc.baseline, "superscript {two:?} {mc:?}");
    let famous = after.items.iter().find(|i| i.text.contains("famous")).unwrap();
    assert!((famous.size - 14.0).abs() < 0.6, "{famous:?}");
    // The list marker hangs before the text, the underline is drawn.
    let bullet = after.items.iter().find(|i| i.text.trim() == "•").unwrap_or_else(|| panic!("{:?}", texts(&after.items)));
    let the = after.items.iter().find(|i| i.text.starts_with("The")).unwrap();
    assert!(bullet.x < the.x - 0.005, "{bullet:?} {the:?}");
    assert!(page_content(&out).contains(" h f Q"), "no underline drawn");
    // Space before moved the paragraph down.
    let old_top = pt.items.iter().find(|i| i.text.starts_with("The quick")).unwrap().baseline;
    assert!((the.baseline - old_top) * 792.0 > 4.0, "{} {}", the.baseline, old_top);
}

#[test]
fn paragraph_box_and_alignment() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("box.pdf", PARA, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let objects = para_objects(&pt, "The quick");
    let para = pt.paragraphs.iter().find(|p| p.text.starts_with("The quick")).unwrap().clone();
    // A narrower box, centred.
    let format = ParagraphFormat { align: Some(Align::Center), left: Some(para.x + 0.1), right: Some(para.x + para.w - 0.1), ..Default::default() };
    let out = tmp("box-out.pdf");
    let edit = TextEdit::Paragraph { page: 0, objects, text: para.text.clone(), fit: false, push_down: true, flow: false, spans: Vec::new(), format };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    let p2 = after.paragraphs.iter().find(|p| p.text.starts_with("The quick")).unwrap();
    assert!(p2.lines > para.lines, "{} lines", p2.lines);
    assert!(p2.x >= para.x + 0.09 && p2.x + p2.w <= para.x + para.w - 0.09, "{p2:?}");
    let mid = para.x + para.w / 2.0;
    for i in &p2.items {
        let it = &after.items[*i];
        assert!(((it.x + it.w / 2.0) - mid).abs() < 0.02, "line not centred: {it:?}");
    }
}

#[test]
fn runs_get_lines_scripts_spacing_and_families() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("deco.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = item(&items, "Hello world");
    let second = item(&items, "Second line");
    let out = tmp("deco-out.pdf");
    let edits = [
        TextEdit::Restyle {
            page: 0,
            objects: hello.objects.clone(),
            text: None,
            change: StyleChange { underline: Some(true), letter_spacing: Some(0.2), family: Some("Liberation Serif".into()), ..Default::default() },
            fit: false,
        },
        TextEdit::Restyle { page: 0, objects: second.objects.clone(), text: None, change: StyleChange { script: Some(Script::Sub), strike: Some(true), scale: Some(0.8), ..Default::default() }, fit: false },
    ];
    let report = apply_edits(&input, None, &edits, &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let h = after.iter().find(|i| i.text.contains("Hello")).unwrap();
    assert!(h.w > hello.w * 1.15, "letter spacing widens the run: {h:?} {hello:?} {:?}", report.notes);
    if std::path::Path::new("/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf").exists() {
        assert!(h.font.contains("Serif"), "{h:?}");
    }
    let s = after.iter().find(|i| i.text.contains("Second")).unwrap();
    assert!(s.size < second.size * 0.8 && s.baseline > second.baseline, "subscript: {s:?} {second:?}");
    assert!(page_content(&out).matches(" h f Q").count() >= 2, "underline and strike-through drawn");
}

/// Makes the one-page PDF at `path` tagged: a Document element holding one P
/// element for marked-content id 0 of the page.
fn tag_pdf(path: &Path) {
    let mut doc = Document::load(path).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let root_id = doc.new_object_id();
    let docel = doc.new_object_id();
    let p = doc.add_object(dictionary! { "Type" => "StructElem", "S" => "P", "P" => docel, "Pg" => page, "K" => 0 });
    doc.objects.insert(docel, Object::Dictionary(dictionary! { "Type" => "StructElem", "S" => "Document", "P" => root_id, "K" => vec![Object::Reference(p)] }));
    let arr = doc.add_object(Object::Array(vec![Object::Reference(p)]));
    doc.objects.insert(
        root_id,
        Object::Dictionary(dictionary! { "Type" => "StructTreeRoot", "K" => docel, "ParentTree" => dictionary! { "Nums" => vec![0.into(), Object::Reference(arr)] }, "ParentTreeNextKey" => 1 }),
    );
    doc.get_dictionary_mut(page).unwrap().set("StructParents", 0);
    let cat = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let c = doc.get_dictionary_mut(cat).unwrap();
    c.set("StructTreeRoot", root_id);
    c.set("MarkInfo", dictionary! { "Marked" => true });
    doc.save(path).unwrap();
}

/// Checks that marked-content sequences opened inside a text object end in it.
fn assert_nesting(content: &str) {
    let mut stack: Vec<bool> = Vec::new();
    let mut in_bt = false;
    for tok in content.split_whitespace() {
        match tok {
            "BT" => in_bt = true,
            "ET" => {
                assert!(!stack.iter().any(|t| *t), "marked content open at ET: {content}");
                in_bt = false;
            }
            "BDC" | "BMC" => stack.push(in_bt),
            "EMC" => {
                assert!(stack.pop().is_some(), "unbalanced EMC: {content}");
            }
            _ => {}
        }
    }
    assert!(stack.is_empty(), "unclosed marked content: {content}");
}

#[test]
fn tagged_pdfs_keep_their_structure() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("tagged.pdf", "BT /F1 12 Tf 72 700 Td /P <</MCID 0 /ActualText (Hello world)>> BDC (Hello world) Tj EMC 0 -20 Td (Untagged) Tj ET", 0);
    tag_pdf(&input);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = item(&items, "Hello world");
    let out = tmp("tagged-out.pdf");
    let edits = [
        TextEdit::Restyle { page: 0, objects: hello.objects.clone(), text: Some("Hello brave new world".into()), change: StyleChange { bold: Some(true), ..Default::default() }, fit: false },
        TextEdit::Insert { page: 0, x: 0.1, y: 0.5, text: "Added text".into(), size: 12.0, color: [0, 0, 0], style: NewTextStyle::default() },
    ];
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let content = page_content(&out);
    assert_nesting(&content);
    assert!(!content.contains("ActualText"), "stale ActualText kept: {content}");
    let after = texts(&text_items(&out, None, 0, None).unwrap()).join(" ");
    assert!(after.contains("Hello brave new world") && after.contains("Added text"), "{after}");
    // The P element now holds the new pieces too, and the new text has an element of its own.
    let doc = Document::load(&out).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let cat = doc.catalog().unwrap();
    let root = doc.get_dictionary(cat.get(b"StructTreeRoot").unwrap().as_reference().unwrap()).unwrap();
    let nums = root.get(b"ParentTree").unwrap().as_dict().unwrap().get(b"Nums").unwrap().as_array().unwrap();
    let arr = doc.get_object(nums[1].as_reference().unwrap()).unwrap().as_array().unwrap();
    assert!(arr.len() >= 4, "{arr:?}");
    let p_elem = doc.get_dictionary(arr[0].as_reference().unwrap()).unwrap();
    let kids = p_elem.get(b"K").unwrap().as_array().unwrap();
    assert!(kids.len() >= 3, "{kids:?}");
    for k in kids {
        let id = k.as_i64().unwrap();
        assert!(content.contains(&format!("/MCID {id}")), "MCID {id} not in the content: {content}");
    }
    let last = doc.get_dictionary(arr.last().unwrap().as_reference().unwrap()).unwrap();
    assert_eq!(last.get(b"S").unwrap().as_name().unwrap(), b"P");
    assert_eq!(last.get(b"Pg").unwrap().as_reference().unwrap(), page);
}

#[test]
fn pdfa_and_signed_files() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("pdfa.pdf", LINES, 0);
    {
        let mut doc = Document::load(&input).unwrap();
        let xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" pdfaid:part="1" pdfaid:conformance="B" xmp:ModifyDate="2020-01-01T00:00:00Z" xmp:MetadataDate="2020-01-01T00:00:00Z"/></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
        let meta = doc.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, xmp.as_bytes().to_vec()));
        let info = doc.add_object(dictionary! { "ModDate" => Object::string_literal("D:20200101000000Z") });
        doc.trailer.set("Info", info);
        let sig = doc.add_object(dictionary! { "FT" => "Sig", "T" => Object::string_literal("Approval"), "V" => dictionary! { "Type" => "Sig" } });
        let cat = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let c = doc.get_dictionary_mut(cat).unwrap();
        c.set("Metadata", meta);
        c.set("AcroForm", dictionary! { "Fields" => vec![Object::Reference(sig)], "SigFlags" => 3 });
        doc.save(&input).unwrap();
    }
    let status = pdf2word_core::edit::document_status(&input, None).unwrap();
    assert_eq!(status.pdfa.as_deref(), Some("PDF/A-1b"));
    assert_eq!(status.signatures, vec!["Approval".to_string()]);
    assert!(!status.tagged);
    let out = tmp("pdfa-out.pdf");
    let insert = TextEdit::Insert { page: 0, x: 0.1, y: 0.5, text: "Ünïcödé added".into(), size: 12.0, color: [0, 0, 0], style: NewTextStyle::default() };
    let report = apply_edits(&input, None, &[insert], &out, None).unwrap();
    let notes = report.notes.join(" ");
    assert!(notes.contains("signed (Approval)") && notes.contains("PDF/A-1b"), "{notes}");
    let doc = Document::load(&out).unwrap();
    let info = doc.get_dictionary(doc.trailer.get(b"Info").unwrap().as_reference().unwrap()).unwrap();
    let mod_date = String::from_utf8_lossy(info.get(b"ModDate").unwrap().as_str().unwrap()).into_owned();
    assert!(!mod_date.starts_with("D:2020"), "{mod_date}");
    let meta_id = doc.catalog().unwrap().get(b"Metadata").unwrap().as_reference().unwrap();
    let meta = doc.get_object(meta_id).unwrap().as_stream().unwrap();
    assert!(!meta.dict.has(b"Filter"), "PDF/A metadata is not compressed");
    let xmp = String::from_utf8_lossy(&meta.content).into_owned();
    let ymd = format!("{}-{}-{}", &mod_date[2..6], &mod_date[6..8], &mod_date[8..10]);
    assert!(xmp.contains(&format!("xmp:ModifyDate=\"{ymd}")), "{xmp} {mod_date}");
    // The embedded font subset lists its CIDs.
    assert!(doc.objects.values().any(|o| o.as_dict().is_ok_and(|d| d.has(b"CIDSet"))));
}

#[test]
fn glyphs_are_checked_before_editing() {
    if !pdfium_available() {
        return;
    }
    // A standard font that is not embedded can show its whole encoding.
    let input = make_pdf("check-glyphs.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = item(&items, "Hello world");
    let check = pdf2word_core::edit::check_glyphs(&input, None, 0, &hello.objects, "Héllo wörld", None).unwrap();
    assert!(check.missing.is_empty(), "{check:?}");
    // An embedded subset lacks most letters; the closest installed font shows them.
    let input = fixture("embedded.pdf");
    let items = text_items(&input, None, 0, None).unwrap();
    let first = items.iter().find(|i| i.text.trim().len() > 3).unwrap();
    let check = pdf2word_core::edit::check_glyphs(&input, None, 0, &first.objects, "Zebra ☃ Ж", None).unwrap();
    assert!(check.missing.contains(&'☃'), "{check:?}");
    assert!(check.substitute.is_some(), "{check:?}");
}

/// Objects of the items whose text starts with one of `starts`.
fn items_objects(pt: &pdf2word_core::edit::PageText, starts: &[&str]) -> Vec<Vec<usize>> {
    pt.items.iter().filter(|i| starts.iter().any(|s| i.text.starts_with(s))).flat_map(|i| i.objects.clone()).collect()
}

fn paragraph_text(pt: &pdf2word_core::edit::PageText) -> Vec<String> {
    pt.paragraphs.iter().map(|p| p.text.clone()).collect()
}

#[test]
fn paragraphs_are_merged_and_split() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 12 Tf 72 700 Td 14 TL (The first paragraph has a line) Tj T* (that continues on a second line) Tj T* (and ends on a third line.) Tj 0 -28 Td (The second paragraph starts here) Tj T* (and ends here.) Tj 0 -40 Td (Footer) Tj ET";
    let input = make_pdf("merge.pdf", content, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    assert_eq!(pt.paragraphs.len(), 3, "{:?}", paragraph_text(&pt));

    // Two paragraphs given together become one.
    let mut objects = para_objects(&pt, "The first");
    objects.extend(para_objects(&pt, "The second"));
    let text = "One paragraph made of both, long enough to need several lines in this column of text.".to_string();
    let out = tmp("merged.pdf");
    let edit = TextEdit::Paragraph { page: 0, objects, text: text.clone(), fit: false, push_down: true, flow: false, spans: Vec::new(), format: Default::default() };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    let all = paragraph_text(&after).join(" | ");
    assert!(!all.contains("second paragraph") && !all.contains("third line"), "{all}");
    assert!(after.paragraphs.iter().any(|p| p.text == text), "{all}");
    assert!(all.contains("Footer"), "{all}");

    // Some lines of a paragraph given alone are split off; the others stay.
    let objects = items_objects(&pt, &["that continues", "and ends on"]);
    let out = tmp("split.pdf");
    let edit = TextEdit::Paragraph { page: 0, objects, text: "A new ending.".into(), fit: false, push_down: true, flow: false, spans: Vec::new(), format: Default::default() };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let first = item(&after, "The first paragraph has a line");
    let orig = item(&text_items(&input, None, 0, None).unwrap(), "The first paragraph has a line").clone();
    assert!((first.x - orig.x).abs() < 1e-3 && (first.y - orig.y).abs() < 1e-3);
    let words = texts(&after).join(" ");
    assert!(words.contains("A new ending.") && !words.contains("continues") && words.contains("The second paragraph starts here"), "{words}");
}

/// Tags a one-page PDF: structure elements (role, marked-content ids).
fn tag_pdf_with(path: &Path, elems: &[(&str, &[i64])]) {
    let mut doc = Document::load(path).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let root_id = doc.new_object_id();
    let docel = doc.new_object_id();
    let mut kids = Vec::new();
    let mut by_mcid: Vec<Object> = Vec::new();
    for (role, mcids) in elems {
        let k: Vec<Object> = mcids.iter().map(|m| Object::Integer(*m)).collect();
        let e = doc.add_object(dictionary! { "Type" => "StructElem", "S" => *role, "P" => docel, "Pg" => page, "K" => k });
        kids.push(Object::Reference(e));
        for m in *mcids {
            while by_mcid.len() <= *m as usize {
                by_mcid.push(Object::Null);
            }
            by_mcid[*m as usize] = Object::Reference(e);
        }
    }
    doc.objects.insert(docel, Object::Dictionary(dictionary! { "Type" => "StructElem", "S" => "Document", "P" => root_id, "K" => kids }));
    let arr = doc.add_object(Object::Array(by_mcid));
    doc.objects.insert(
        root_id,
        Object::Dictionary(dictionary! { "Type" => "StructTreeRoot", "K" => docel, "ParentTree" => dictionary! { "Nums" => vec![0.into(), Object::Reference(arr)] }, "ParentTreeNextKey" => 1 }),
    );
    doc.get_dictionary_mut(page).unwrap().set("StructParents", 0);
    let cat = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let c = doc.get_dictionary_mut(cat).unwrap();
    c.set("StructTreeRoot", root_id);
    c.set("MarkInfo", dictionary! { "Marked" => true });
    doc.save(path).unwrap();
}

#[test]
fn tagged_pages_have_the_paragraphs_of_their_structure() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 12 Tf 72 700 Td 14 TL /H1 <</MCID 0>> BDC (A heading line in body size) Tj EMC T* /P <</MCID 1>> BDC (body text that follows the heading) Tj EMC T* /P <</MCID 2>> BDC (and goes on here.) Tj EMC 0 -28 Td /P <</MCID 3>> BDC (still the same paragraph) Tj EMC 0 -40 Td (Untagged line) Tj ET";
    let input = make_pdf("tag-paras.pdf", content, 0);
    let untagged = page_text(&input, None, 0, None).unwrap();
    assert!(untagged.paragraphs.iter().any(|p| p.text.starts_with("A heading line in body size body text")), "{:?}", paragraph_text(&untagged));
    tag_pdf_with(&input, &[("H1", &[0]), ("P", &[1, 2, 3])]);
    let pt = page_text(&input, None, 0, None).unwrap();
    let paras: Vec<(String, Option<String>)> = pt.paragraphs.iter().map(|p| (p.text.clone(), p.role.clone())).collect();
    assert_eq!(
        paras,
        vec![
            ("A heading line in body size".to_string(), Some("H1".to_string())),
            ("body text that follows the heading and goes on here. still the same paragraph".to_string(), Some("P".to_string())),
            ("Untagged line".to_string(), None),
        ]
    );
    // Editing the structure's paragraph rewraps all of it.
    let objects = para_objects(&pt, "body text");
    let out = tmp("tag-paras-out.pdf");
    let text = "The body of the section, rewritten as one paragraph.".to_string();
    let edit = TextEdit::Paragraph { page: 0, objects, text: text.clone(), fit: false, push_down: true, flow: false, spans: Vec::new(), format: Default::default() };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = paragraph_text(&page_text(&out, None, 0, None).unwrap()).join(" | ");
    assert!(after.contains(&text) && !after.contains("still the same") && after.contains("A heading line"), "{after}");
    assert_nesting(&page_content(&out));
}

/// A page with a form (text, multi-line, comb, combo, list, check box, radio
/// buttons) and a free-text callout.
fn form_pdf(name: &str) -> PathBuf {
    let path = make_pdf(name, "BT /F1 12 Tf 72 740 Td (A form) Tj ET", 0);
    let mut doc = Document::load(&path).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let helv = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let rect = |x: i64, y: i64, w: i64, h: i64| Object::Array(vec![x.into(), y.into(), (x + w).into(), (y + h).into()]);
    let mk = dictionary! { "BG" => vec![Object::Real(0.9)], "BC" => vec![0.into(), 0.into(), 1.into()] };
    let mut annots = Vec::new();
    let mut fields = Vec::new();
    let mut widget = |doc: &mut Document, extra: lopdf::Dictionary| {
        let mut d = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "P" => page, "DA" => Object::string_literal("/Helv 10 Tf 0 g"), "MK" => mk.clone() };
        for (k, v) in extra.into_iter() {
            d.set(k, v);
        }
        let id = doc.add_object(d);
        annots.push(Object::Reference(id));
        fields.push(Object::Reference(id));
        id
    };
    widget(&mut doc, dictionary! { "FT" => "Tx", "T" => Object::string_literal("name"), "Rect" => rect(72, 680, 200, 20), "V" => Object::string_literal("Old name") });
    widget(&mut doc, dictionary! { "FT" => "Tx", "T" => Object::string_literal("notes"), "Ff" => 1 << 12, "Rect" => rect(72, 600, 200, 60), "DA" => Object::string_literal("/Helv 0 Tf 0 0 1 rg") });
    widget(&mut doc, dictionary! { "FT" => "Tx", "T" => Object::string_literal("zip"), "Ff" => 1 << 24, "MaxLen" => 5, "Rect" => rect(72, 560, 100, 20) });
    let opts = || Object::Array(vec![Object::string_literal("Red"), Object::Array(vec![Object::string_literal("g"), Object::string_literal("Green")]), Object::string_literal("Blue")]);
    widget(&mut doc, dictionary! { "FT" => "Ch", "T" => Object::string_literal("colour"), "Ff" => 1 << 17, "Opt" => opts(), "Rect" => rect(300, 680, 120, 20) });
    widget(&mut doc, dictionary! { "FT" => "Ch", "T" => Object::string_literal("list"), "Opt" => opts(), "Rect" => rect(300, 600, 120, 60) });
    let ap = |doc: &mut Document, state: &str| {
        let on = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 12.into(), 12.into()] }, b"0 0 12 12 re f".to_vec()));
        let off = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 12.into(), 12.into()] }, Vec::new()));
        let mut n = lopdf::Dictionary::new();
        n.set(state.as_bytes().to_vec(), on);
        n.set("Off", off);
        dictionary! { "N" => n }
    };
    let ap_yes = ap(&mut doc, "Yes");
    widget(&mut doc, dictionary! { "FT" => "Btn", "T" => Object::string_literal("agree"), "Rect" => rect(72, 520, 12, 12), "AP" => ap_yes, "AS" => "Off" });
    // Radio buttons: a field with two widgets.
    let radio = doc.new_object_id();
    let mut kids = Vec::new();
    for (i, state) in ["a", "b"].iter().enumerate() {
        let apd = ap(&mut doc, state);
        let id = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "P" => page, "Parent" => radio, "Rect" => rect(200 + 20 * i as i64, 520, 12, 12), "AP" => apd, "AS" => "Off" });
        kids.push(Object::Reference(id));
        annots.push(Object::Reference(id));
    }
    doc.objects.insert(radio, Object::Dictionary(dictionary! { "FT" => "Btn", "Ff" => 1 << 15, "T" => Object::string_literal("size"), "Kids" => kids }));
    fields.push(Object::Reference(radio));
    // A free-text callout with a border and a callout line in its appearance.
    let ft_ap = doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![300.into(), 400.into(), 500.into(), 480.into()], "Resources" => dictionary! { "Font" => dictionary! { "Helv" => helv } } },
        b"1 0 0 RG 1 w 340 410 159 69 re S 300 400 m 340 420 l S BT /Helv 12 Tf 344 460 Td (Old note) Tj ET".to_vec(),
    ));
    let ft = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "FreeText", "Rect" => rect(300, 400, 200, 80), "RD" => vec![40.into(), 0.into(), 0.into(), 10.into()],
        "Contents" => Object::string_literal("Old note"), "DA" => Object::string_literal("/Helv 12 Tf 1 0 0 rg"), "AP" => dictionary! { "N" => ft_ap },
        "RC" => Object::string_literal("<body><p>Old note</p></body>"),
    });
    annots.push(Object::Reference(ft));
    doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
    let form = doc.add_object(dictionary! { "Fields" => fields, "DR" => dictionary! { "Font" => dictionary! { "Helv" => helv } }, "DA" => Object::string_literal("/Helv 0 Tf 0 g") });
    let cat = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(cat).unwrap().set("AcroForm", form);
    doc.save(&path).unwrap();
    path
}

/// Text drawn by an annotation's normal appearance (state `state` for buttons).
fn appearance_text(doc: &Document, annot: &lopdf::Dictionary) -> String {
    let n = annot.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap();
    let id = n.as_reference().unwrap();
    let s = doc.get_object(id).unwrap().as_stream().unwrap();
    String::from_utf8_lossy(&s.decompressed_content().unwrap_or_else(|_| s.content.clone())).into_owned()
}

#[test]
fn form_fields_and_free_text_are_edited() {
    if !pdfium_available() {
        return;
    }
    let input = form_pdf("form.pdf");
    let items = annotation_texts(&input, None, Some(0)).unwrap();
    let kinds: Vec<(AnnotKind, &str, &str)> = items.iter().map(|i| (i.kind, i.name.as_str(), i.value.as_str())).collect();
    assert_eq!(
        kinds,
        vec![
            (AnnotKind::TextField, "name", "Old name"),
            (AnnotKind::TextField, "notes", ""),
            (AnnotKind::TextField, "zip", ""),
            (AnnotKind::ComboBox, "colour", ""),
            (AnnotKind::ListBox, "list", ""),
            (AnnotKind::CheckBox, "agree", "Off"),
            (AnnotKind::RadioButton, "size", "Off"),
            (AnnotKind::RadioButton, "size", "Off"),
            (AnnotKind::FreeText, "", "Old note"),
        ]
    );
    let name = &items[0];
    assert!((name.x - 72.0 / 612.0).abs() < 1e-4 && (name.y - (792.0 - 700.0) / 792.0).abs() < 1e-4, "{name:?}");
    assert_eq!(items[3].options, vec!["Red", "Green", "Blue"]);
    assert_eq!(items[5].on_state.as_deref(), Some("Yes"));

    let set = |annot: usize, text: &str| TextEdit::AnnotationText { page: 0, annot, text: text.into() };
    let out = tmp("form-out.pdf");
    let edits = [
        set(0, "Zoë Ångström"),
        set(1, "A long note that has to wrap over several lines of the multi-line field to fit in it."),
        set(2, "12345"),
        set(3, "Green"),
        set(4, "Blue"),
        set(5, "on"),
        set(7, "b"),
        set(8, "A new note\nwith two lines"),
    ];
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let after = annotation_texts(&out, None, Some(0)).unwrap();
    let values: Vec<&str> = after.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(values, vec!["Zoë Ångström", edits_text(&edits[1]), "12345", "g", "Blue", "Yes", "b", "b", "A new note\nwith two lines"]);

    let doc = Document::load(&out).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let annots: Vec<lopdf::Dictionary> = doc.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap().iter().map(|o| doc.get_dictionary(o.as_reference().unwrap()).unwrap().clone()).collect();
    // Text fields get an appearance in an embedded font, with their background and border.
    let ap = appearance_text(&doc, &annots[0]);
    assert!(ap.contains("/Tx BMC") && ap.contains(" re f") && ap.contains(" re S") && ap.contains("TJ"), "{ap}");
    // The multi-line field wraps (automatic size): several lines.
    assert!(appearance_text(&doc, &annots[1]).matches("Tm").count() >= 2);
    // Comb: one character per cell.
    assert_eq!(appearance_text(&doc, &annots[2]).matches("Tm").count(), 5);
    // The list box highlights its choice.
    assert!(appearance_text(&doc, &annots[4]).contains("0.6 0.75 0.86 rg"));
    // Buttons: the state is set on each widget.
    assert_eq!(annots[5].get(b"AS").unwrap().as_name().unwrap(), b"Yes");
    assert_eq!(annots[6].get(b"AS").unwrap().as_name().unwrap(), b"Off");
    assert_eq!(annots[7].get(b"AS").unwrap().as_name().unwrap(), b"b");
    // The callout keeps its border and line, drops the old text, and gets two lines.
    let ap = appearance_text(&doc, &annots[8]);
    assert!(ap.contains(" re") && ap.contains(" l") && !ap.contains("Old note") && ap.matches("Tm").count() == 2, "{ap}");
    assert!(!annots[8].get(b"RC").unwrap().as_str().map(|s| String::from_utf8_lossy(s).contains("Old")).unwrap(), "rich text not updated");

    // Values that do not fit the field are refused.
    for (annot, text, want) in [(2, "123456", "at most 5"), (3, "Purple", "not one of the choices"), (5, "maybe", "can be")] {
        let err = apply_edits(&input, None, &[set(annot, text)], &tmp("form-bad.pdf"), None).unwrap_err();
        assert!(format!("{err:#}").contains(want), "{err:#}");
    }
}

fn edits_text(e: &TextEdit) -> &str {
    match e {
        TextEdit::AnnotationText { text, .. } => text,
        _ => "",
    }
}

/// A page with a column of vertical Japanese text (IPA Gothic, Identity-V)
/// starting at (300, 700), and a horizontal line of the same font.
fn vertical_pdf(name: &str, text: &str) -> Option<PathBuf> {
    vertical_columns_pdf(name, &[text], 28.0)
}

/// A page with columns of vertical text (IPA Gothic, Identity-V, 20 pt)
/// from x = 300 leftwards, `pitch` apart, all starting at y = 700, and a
/// horizontal line of text.
fn vertical_columns_pdf(name: &str, columns: &[&str], pitch: f64) -> Option<PathBuf> {
    let text: String = columns.concat();
    let text = text.as_str();
    let data = std::fs::read("/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf").ok()?;
    let face = ttf_parser::Face::parse(&data, 0).ok()?;
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let file_id = doc.add_object(Stream::new(dictionary! { "Length1" => data.len() as i64 }, data.clone()));
    let fd_id = doc.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => "IPAGothic", "Flags" => 4, "FontBBox" => vec![0.into(), (-140).into(), 1000.into(), 880.into()],
        "ItalicAngle" => 0, "Ascent" => 880, "Descent" => -120, "CapHeight" => 700, "StemV" => 80, "FontFile2" => file_id,
    });
    let cid = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "IPAGothic", "CIDToGIDMap" => "Identity", "DW" => 1000,
        "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
        "FontDescriptor" => fd_id,
    });
    let mut chars: Vec<char> = text.chars().chain("横書き".chars()).collect();
    chars.sort();
    chars.dedup();
    let mut cmap = String::from("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /U def 1 begincodespacerange <0000> <FFFF> endcodespacerange\n");
    cmap.push_str(&format!("{} beginbfchar\n", chars.len()));
    for c in &chars {
        let g = face.glyph_index(*c)?.0;
        cmap.push_str(&format!("<{g:04X}> <{:04X}>\n", *c as u32));
    }
    cmap.push_str("endbfchar endcmap CMapName currentdict /CMap defineresource pop end end");
    let tu = doc.add_object(Stream::new(dictionary! {}, cmap.into_bytes()));
    let font = |doc: &mut Document, enc: &str| doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "IPAGothic", "Encoding" => enc, "DescendantFonts" => vec![cid.into()], "ToUnicode" => tu });
    let v = font(&mut doc, "Identity-V");
    let h = font(&mut doc, "Identity-H");
    let hex = |s: &str| s.chars().map(|c| format!("{:04X}", face.glyph_index(c).map(|g| g.0).unwrap_or(0))).collect::<String>();
    let mut content = String::new();
    for (i, col) in columns.iter().enumerate() {
        content.push_str(&format!("BT /FV 20 Tf {} 700 Td <{}> Tj ET ", 300.0 - pitch * i as f64, hex(col)));
    }
    content.push_str(&format!("BT /FH 20 Tf 72 400 Td <{}> Tj ET", hex("横書き")));
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
        "Resources" => dictionary! { "Font" => dictionary! { "FV" => v, "FH" => h } },
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let path = tmp(name);
    doc.save(&path).ok()?;
    Some(path)
}

#[test]
fn vertical_text_is_edited_down_its_column() {
    if !pdfium_available() {
        return;
    }
    let Some(input) = vertical_pdf("vertical.pdf", "縦書きの文") else { return };
    let items = text_items(&input, None, 0, None).unwrap();
    let v = item(&items, "縦書きの文").clone();
    assert!(v.h > v.w * 3.0, "{v:?}");

    // Letters the font has: the column grows down from the same top, same font.
    let out = tmp("vertical-out.pdf");
    let r = apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: v.objects.clone(), text: "縦書きの長い文章".into(), fit: false }], &out, None).unwrap();
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    let after = text_items(&out, None, 0, None).unwrap();
    let n = item(&after, "縦書きの長い文章");
    assert!((n.x - v.x).abs() * 612.0 < 1.0 && (n.y - v.y).abs() * 792.0 < 1.0, "{n:?} vs {v:?}");
    assert!(n.h > v.h * 1.4 && (n.w - v.w).abs() * 612.0 < 2.0, "{n:?}");
    assert!(page_content(&out).contains("/FV 20 Tf"), "the column's own font is used");
    assert!(item(&after, "横書き").w > item(&after, "横書き").h, "the horizontal line is untouched");

    // With fit, the longer text keeps the column's length.
    let out = tmp("vertical-fit.pdf");
    apply_edits(&input, None, &[TextEdit::Replace { page: 0, objects: v.objects.clone(), text: "縦書きの長い文章".into(), fit: true }], &out, None).unwrap();
    let n = item(&text_items(&out, None, 0, None).unwrap(), "縦書きの長い文章").clone();
    assert!((n.h - v.h).abs() / v.h < 0.08 && (n.y - v.y).abs() * 792.0 < 1.5, "{n:?} vs {v:?}");

    // A character the PDF's font lacks comes from an installed font set
    // vertically (Identity-V); the size and colour can change.
    let out = tmp("vertical-restyle.pdf");
    let edit = TextEdit::Restyle { page: 0, objects: v.objects.clone(), text: Some("縦書きの我们".into()), change: StyleChange { size: Some(16.0), color: Some([200, 0, 0]), ..Default::default() }, fit: false };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let doc = Document::load(&out).unwrap();
    let fonts: Vec<&lopdf::Dictionary> = doc.objects.values().filter_map(|o| o.as_dict().ok()).filter(|d| d.has(b"P2WFont")).collect();
    assert!(!fonts.is_empty() && fonts.iter().all(|d| d.get(b"Encoding").unwrap().as_name().unwrap() == b"Identity-V"));
    let n = item(&text_items(&out, None, 0, None).unwrap(), "縦書きの我们").clone();
    assert!(n.h > n.w && (n.x + n.w / 2.0 - v.x - v.w / 2.0).abs() * 612.0 < 2.0, "{n:?}");
    assert!((n.size - 16.0).abs() < 0.5 && n.color == [200, 0, 0], "{n:?}");

    // A font change is refused.
    let edit = TextEdit::Restyle { page: 0, objects: v.objects.clone(), text: None, change: StyleChange { bold: Some(true), ..Default::default() }, fit: false };
    assert!(apply_edits(&input, None, &[edit], &tmp("vertical-bad.pdf"), None).is_err());
}

#[test]
fn vertical_paragraphs_are_rewritten_down_their_columns() {
    if !pdfium_available() {
        return;
    }
    let cols = ["春の川沿いに桜が", "咲き、花びらが水", "面に浮かぶ。"];
    let Some(input) = vertical_columns_pdf("vertical-para.pdf", &cols, 28.0) else { return };
    let pt = page_text(&input, None, 0, None).unwrap();
    let col0 = item(&pt.items, cols[0]).clone();
    assert!(col0.vertical && !item(&pt.items, "横書き").vertical, "{col0:?}");
    // The three columns are one paragraph, read right to left, without spaces.
    let p = &pt.paragraphs[col0.paragraph];
    assert_eq!(p.text, cols.concat());
    assert_eq!(p.items.len(), 3);
    let objects: Vec<_> = p.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let para = |text: &str, fit: bool| TextEdit::Paragraph { page: 0, objects: objects.clone(), text: text.into(), fit, push_down: true, flow: false, spans: vec![], format: Default::default() };
    let columns_of = |path: &Path| {
        let pt = page_text(path, None, 0, None).unwrap();
        let mut v: Vec<TextItem> = pt.items.into_iter().filter(|i| i.vertical).collect();
        v.sort_by(|a, b| b.x.partial_cmp(&a.x).unwrap());
        v
    };

    // Longer text: columns as long as the longest, one more to the left (a
    // full stop hangs at the foot of the last one),
    // the tops level and the pitch kept; a closing mark never starts a column.
    let longer = "春の川沿いに桜が咲き、花びらが水面に浮かび、ゆっくりと流れていく。";
    let out = tmp("vertical-para-out.pdf");
    let r = apply_edits(&input, None, &[para(longer, false)], &out, None).unwrap();
    let v = columns_of(&out);
    assert_eq!(v.iter().map(|i| i.text.as_str()).collect::<String>(), longer);
    assert_eq!(v.len(), 4, "{:?}", v.iter().map(|i| &i.text).collect::<Vec<_>>());
    assert!(v.iter().all(|i| !i.text.starts_with(['、', '。'])));
    for (i, c) in v.iter().enumerate() {
        // (Each column's box starts at the top of its first letter's shape.)
        assert!((c.y - col0.y).abs() * 792.0 < 2.0, "{c:?}");
        assert!(((col0.x - c.x) * 612.0 - 28.0 * i as f32).abs() < 1.0, "{i} {c:?}");
        assert!(c.text.chars().count() <= 9);
    }
    assert!(r.notes.iter().any(|n| n.contains("columns")), "{:?}", r.notes);
    // Again it is one paragraph.
    let pt = page_text(&out, None, 0, None).unwrap();
    assert!(pt.paragraphs.iter().any(|p| p.text == longer && p.items.len() == 4));

    // With fit, the same text takes the paragraph's three columns, smaller.
    let out = tmp("vertical-para-fit.pdf");
    apply_edits(&input, None, &[para(longer, true)], &out, None).unwrap();
    let v = columns_of(&out);
    assert_eq!(v.len(), 3);
    // (A hanging comma may reach one letter past the column's foot.)
    assert!(v[0].size < 20.0 && v[0].h * 792.0 <= col0.h * 792.0 + v[0].size + 1.0, "{:?}", v[0]);
    assert!(v[2].x > col0.x - 2.0 * 28.0 / 612.0 - 0.01);

    // Shorter text: fewer columns; a new line starts a column.
    let out = tmp("vertical-para-short.pdf");
    apply_edits(&input, None, &[para("春が来た。\n桜が咲く。", false)], &out, None).unwrap();
    let v = columns_of(&out);
    assert_eq!(v.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["春が来た。", "桜が咲く。"]);
    assert!(page_content(&out).contains("/FV 20 Tf"), "the paragraph's own font is used");

    // Parts styled differently are refused.
    let mut e = para("春", false);
    if let TextEdit::Paragraph { spans, .. } = &mut e {
        spans.push(StyledSpan { start: 0, end: 1, change: StyleChange { bold: Some(true), ..Default::default() } });
    }
    assert!(apply_edits(&input, None, &[e], &tmp("vertical-para-bad.pdf"), None).is_err());
}

#[test]
fn a_page_of_vertical_writing_is_read_by_paragraph() {
    if !pdfium_available() {
        return;
    }
    // Two paragraphs written down columns from the right under a heading
    // written across (an embedded subset of IPA Gothic, vertical forms).
    let input = fixture("vertical.pdf");
    let pt = page_text(&input, None, 0, None).unwrap();
    let heading = item(&pt.items, "川沿いの四季");
    assert!(!heading.vertical);
    let paras: Vec<_> = pt.paragraphs.iter().filter(|p| pt.items[p.items[0]].vertical).collect();
    assert_eq!(paras.len(), 2, "{:?}", pt.paragraphs.iter().map(|p| &p.text).collect::<Vec<_>>());
    assert!(paras[0].text.starts_with("\u{3000}春になると、") && paras[0].text.ends_with("待っている。") && paras[0].lines == 4, "{:?}", paras[0]);
    assert!(paras[1].text.starts_with("\u{3000}夏には") && paras[1].lines == 2, "{:?}", paras[1]);

    // The first paragraph rewritten: letters its subset lacks come from the
    // installed IPA Gothic; the second paragraph stays.
    let objects: Vec<_> = paras[0].items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let text = "\u{3000}秋には紅葉が川面を赤く染め、冬には雪が静かに降り積もる。";
    let out = tmp("vertical-fixture-out.pdf");
    let edit = TextEdit::Paragraph { page: 0, objects, text: text.into(), fit: false, push_down: true, flow: false, spans: vec![], format: Default::default() };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    let texts: Vec<&str> = after.paragraphs.iter().map(|p| p.text.as_str()).collect();
    assert!(texts.contains(&text) && texts.contains(&paras[1].text.as_str()), "{texts:?}");
}

#[test]
fn vertical_columns_break_where_typesetting_allows() {
    use pdf2word_core::edit::vertical_columns;
    assert_eq!(vertical_columns("あいうえ。かき", 4), ["あいうえ。", "かき"]);
    assert_eq!(vertical_columns("あいう「えお」", 4), ["あいう", "「えお」"]);
    assert_eq!(vertical_columns("あい\nう", 4), ["あい", "う"]);
    assert_eq!(vertical_columns("あいうえおか", 3), ["あいう", "えおか"]);
}

/// A page using Helvetica (/F1) and Helvetica-Bold (/F2).
fn two_font_pdf(name: &str, content: &str) -> PathBuf {
    let path = make_pdf(name, content, 0);
    let mut doc = Document::load(&path).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let bold = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold", "Encoding" => "WinAnsiEncoding" });
    let res = doc.get_dictionary_mut(page).unwrap().get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
    res.get_mut(b"Font").unwrap().as_dict_mut().unwrap().set("F2", bold);
    doc.save(&path).unwrap();
    path
}

#[test]
fn long_searches_report_progress_and_can_be_stopped() {
    if !pdfium_available() {
        return;
    }
    let page = two_font_pdf("find-progress-page.pdf", "BT /F1 12 Tf 72 700 Td (A word on every page.) Tj ET");
    let input = tmp("find-progress.pdf");
    let copies: Vec<_> = (0..5).map(|_| (page.clone(), None)).collect();
    pdf2word_core::pages::merge(&copies, &input).unwrap();
    let mut seen = Vec::new();
    let found = find_text_progress(&input, None, "word", FindOptions::default(), &StyleFilter::default(), None, None, &mut |done, total, so_far| {
        seen.push((done, total, so_far.len()))
    })
    .unwrap();
    assert_eq!(found.len(), 5);
    assert_eq!(seen, vec![(1, 5, 1), (2, 5, 2), (3, 5, 3), (4, 5, 4), (5, 5, 5)]);

    // Stopped after the second page: the matches so far are kept.
    let cancel = pdf2word_core::CancelToken::new();
    let found = find_text_progress(&input, None, "word", FindOptions::default(), &StyleFilter::default(), None, Some(&cancel), &mut |done, _, _| {
        if done == 2 {
            cancel.cancel()
        }
    })
    .unwrap();
    assert_eq!(found.len(), 2);
}

#[test]
fn regular_expressions_and_styles_are_found_and_replaced() {
    if !pdfium_available() {
        return;
    }
    let input = two_font_pdf(
        "find-styles.pdf",
        "BT /F1 12 Tf 72 700 Td (Invoice dated 2024-05-17, due 2024-06-30.) Tj ET BT /F2 12 Tf 72 680 Td (Important:) Tj /F1 12 Tf ( read the terms, the whole terms.) Tj ET",
    );
    // Regular expression with groups in the replacement.
    let opts = FindOptions { regex: true, ..Default::default() };
    let found = find_text(&input, None, r"(\d{4})-(\d{2})-(\d{2})", opts, None).unwrap();
    assert_eq!(found.iter().map(|m| m.found.as_str()).collect::<Vec<_>>(), vec!["2024-05-17", "2024-06-30"]);
    let out = tmp("find-regex.pdf");
    let (n, _) = find_replace(&input, None, r"(\d{4})-(\d{2})-(\d{2})", "$3/$2/$1", opts, &out, None).unwrap();
    assert_eq!(n, 2);
    let words = texts(&text_items(&out, None, 0, None).unwrap()).join(" ");
    assert!(words.contains("Invoice dated 17/05/2024, due 30/06/2024."), "{words}");

    // By look: all bold text, and a word only where it is not bold.
    let bold = StyleFilter { bold: Some(true), ..Default::default() };
    let found = find_text_with(&input, None, "", FindOptions::default(), &bold, None).unwrap();
    assert_eq!(found.iter().map(|m| m.found.as_str()).collect::<Vec<_>>(), vec!["Important:"]);
    let regular = StyleFilter { bold: Some(false), font: Some("Helvetica".into()), ..Default::default() };
    assert_eq!(find_text_with(&input, None, "Important", FindOptions::default(), &regular, None).unwrap().len(), 0);
    assert_eq!(find_text_with(&input, None, "terms", FindOptions::default(), &regular, None).unwrap().len(), 2);
    let big = StyleFilter { min_size: Some(14.0), ..Default::default() };
    assert!(find_text_with(&input, None, "terms", FindOptions::default(), &big, None).unwrap().is_empty());

    // Replacing with a look of its own: only the new words are bold and red.
    let matches = find_text(&input, None, "whole terms", FindOptions::default(), None).unwrap();
    let out = tmp("find-styled.pdf");
    let change = StyleChange { bold: Some(true), color: Some([200, 0, 0]), ..Default::default() };
    replace_matches_styled(&input, None, &matches, "full conditions", &change, &out, None).unwrap();
    let items = text_items(&out, None, 0, None).unwrap();
    let all = texts(&items).join("|");
    assert!(all.contains("full conditions"), "{all}");
    let new = items.iter().find(|i| i.text.contains("full conditions")).unwrap();
    assert!(new.bold && new.color == [200, 0, 0] && !new.text.contains("read"), "{new:?}");
    let rest = items.iter().find(|i| i.text.contains("read the terms")).unwrap();
    assert!(!rest.bold && rest.color == [0, 0, 0], "{rest:?}");
    // On one line, in order, without overlapping.
    assert!((new.baseline - rest.baseline).abs() < 0.002 && new.x >= rest.x + rest.w - 0.002, "{rest:?} {new:?}");
}

#[test]
fn spelling_is_checked_with_dictionaries() {
    if !pdfium_available() || !pdf2word_core::edit::dictionaries().iter().any(|(n, _)| n.starts_with("en")) {
        return;
    }
    let input = make_pdf("spelling.pdf", "BT /F1 12 Tf 72 700 Td (This sentense has a mispelled word, but NASA and iPhone are fine.) Tj ET", 0);
    let report = spell_check(&input, None, None, &[], None).unwrap();
    let words: Vec<&str> = report.misspellings.iter().map(|m| m.found.found.as_str()).collect();
    assert_eq!(words, vec!["sentense", "mispelled"]);
    assert!(report.misspellings[0].suggestions.iter().any(|s| s == "sentence"), "{:?}", report.misspellings[0].suggestions);
    assert!(report.misspellings[1].suggestions.iter().any(|s| s == "misspelled"));
    // Ignored words, and a fix applied with the match.
    let report = spell_check(&input, None, None, &["Sentense".into()], None).unwrap();
    assert_eq!(report.misspellings.len(), 1);
    let out = tmp("spelling-fixed.pdf");
    let m = &report.misspellings[0];
    pdf2word_core::edit::replace_matches(&input, None, std::slice::from_ref(&m.found), &m.suggestions[0], &out, None).unwrap();
    assert!(texts(&text_items(&out, None, 0, None).unwrap()).join(" ").contains("a misspelled word"));
}

#[test]
fn edit_history_keeps_only_what_each_edit_added() {
    if !pdfium_available() {
        return;
    }
    let input = fixture("report.pdf");
    let dir = tmp("history");
    let _ = std::fs::remove_dir_all(&dir);
    let mut h = pdf2word_core::edit::History::new(&input, &dir);
    let size = std::fs::metadata(&input).unwrap().len();
    let mut texts_after = Vec::new();
    for (i, word) in ["Annual", "Yearly", "Biennial"].iter().enumerate() {
        let out = tmp(&format!("history-step{i}.pdf"));
        let prev = h.current();
        let found = find_text(&prev, None, if i == 0 { "Quarterly" } else { ["Annual", "Yearly"][i - 1] }, FindOptions::default(), None).unwrap();
        pdf2word_core::edit::replace_matches(&prev, None, &found, word, &out, None).unwrap();
        let cur = h.commit(&out).unwrap();
        texts_after.push(texts(&text_items(&cur, None, 0, None).unwrap()).join(" "));
    }
    // Three versions: the current file and the bytes each edit appended,
    // no copies of earlier versions.
    let cur = std::fs::metadata(h.current()).unwrap().len();
    assert_eq!(h.disk_usage(), cur + (cur - size), "{size}-byte original");
    h.undo().unwrap();
    assert_eq!(texts(&text_items(&h.current(), None, 0, None).unwrap()).join(" "), texts_after[1]);
    h.undo().unwrap();
    h.redo().unwrap();
    assert_eq!(texts(&text_items(&h.current(), None, 0, None).unwrap()).join(" "), texts_after[1]);
    h.clear();
}

/// Applies `edits` and checks that nothing else on the pages changed.
fn assert_clean_edit(name: &str, input: &Path, edits: Vec<TextEdit>) {
    let out = tmp(&format!("quality-{name}.pdf"));
    apply_edits(input, None, &edits, &out, None).unwrap_or_else(|e| panic!("{name}: {e:#}"));
    let q = check_edits(input, &out, None, &edits, None).unwrap();
    for p in &q.pages {
        assert!(p.unexpected.is_empty() && p.text_moved.is_empty(), "{name}: page {} changed outside the edit: {:?} moved {:?}", p.page + 1, p.unexpected, p.text_moved);
    }
    assert!(q.score >= 99.9, "{name}: score {}", q.score);
    assert!(q.pages.iter().any(|p| !p.changed.is_empty()), "{name}: nothing changed {q:?} {}", out.display());
}

#[test]
fn edits_change_nothing_outside_their_place() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 12 Tf 72 700 Td 14 TL (The first paragraph has a line) Tj T* (that continues on a second line) Tj T* (and ends on a third line.) Tj 0 -28 Td (The second paragraph starts here) Tj T* (and ends here.) Tj ET BT /F1 10 Tf 400 700 Td (Side note) Tj ET BT /F1 9 Tf 72 100 Td (Footer text) Tj ET";
    let input = make_pdf("quality.pdf", content, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let it = |t: &str| item(&pt.items, t).objects.clone();
    assert_clean_edit("replace", &input, vec![TextEdit::Replace { page: 0, objects: it("and ends here."), text: "and ends right here.".into(), fit: false }]);
    assert_clean_edit("delete", &input, vec![TextEdit::Delete { page: 0, objects: it("Side note") }]);
    assert_clean_edit("restyle", &input, vec![TextEdit::Restyle { page: 0, objects: it("Footer text"), text: None, change: StyleChange { bold: Some(true), color: Some([200, 0, 0]), ..Default::default() }, fit: false }]);
    assert_clean_edit("insert", &input, vec![TextEdit::Insert { page: 0, x: 0.12, y: 0.5, text: "Inserted".into(), size: 12.0, color: [0, 0, 0], style: NewTextStyle::default() }]);
    assert_clean_edit("redact", &input, vec![TextEdit::Redact { page: 0, x: 0.64, y: 0.1, w: 0.2, h: 0.04, fill: None }]);
    let objects = para_objects(&pt, "The first");
    let text = "The first paragraph, rewritten to be quite a bit longer than it was, so that it needs more lines and pushes the next one down.".to_string();
    assert_clean_edit("paragraph", &input, vec![TextEdit::Paragraph { page: 0, objects, text, fit: false, push_down: true, flow: false, spans: Vec::new(), format: Default::default() }]);
    let form = form_pdf("quality-form-in.pdf");
    assert_clean_edit("form", &form, vec![TextEdit::AnnotationText { page: 0, annot: 0, text: "New name".into() }]);

    // A change the edits do not account for is caught.
    let out = tmp("quality-sneaky.pdf");
    let moved = TextEdit::Move { page: 0, objects: it("Side note"), dx: 0.0, dy: 0.05 };
    apply_edits(&input, None, &[moved], &out, None).unwrap();
    let claimed = [TextEdit::Delete { page: 0, objects: it("Footer text") }];
    let q = check_edits(&input, &out, None, &claimed, None).unwrap();
    let p = &q.pages[0];
    assert!(!p.unexpected.is_empty() && p.text_moved == vec!["Side note".to_string()] && q.score < 90.0, "{q:?}");
    // The unexpected area is where the note was and went.
    assert!(p.unexpected.iter().any(|r| r[0] < 400.0 / 612.0 + 0.02 && r[0] + r[2] > 400.0 / 612.0), "{:?}", p.unexpected);
}

#[test]
fn text_boxes_wrap_inside_their_width() {
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("box.pdf", "BT /F1 12 Tf 72 700 Td (Heading) Tj ET", 0);
    let text = "A text box wraps its words onto as many lines as it needs.\nA new line starts a new paragraph.".to_string();
    let style = NewTextStyle { width: Some(0.3), align: Some(Align::Center), ..Default::default() };
    let edit = TextEdit::Insert { page: 0, x: 0.2, y: 0.3, text, size: 11.0, color: [0, 0, 0], style };
    assert_clean_edit("box", &input, vec![edit]);
    let pt = page_text(&tmp("quality-box.pdf"), None, 0, None).unwrap();
    let lines: Vec<&TextItem> = pt.items.iter().filter(|i| i.text != "Heading").collect();
    assert!(lines.len() == 3 && lines[2].text.starts_with("A new line"), "{:?}", lines.iter().map(|i| &i.text).collect::<Vec<_>>());
    for l in &lines {
        assert!(l.x >= 0.2 - 0.005 && l.x + l.w <= 0.5 + 0.005, "{} at {}..{}", l.text, l.x, l.x + l.w);
    }
    // Centred: the short last line sits in the middle of the box.
    let last = lines.iter().max_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
    assert!((last.x + last.w / 2.0 - 0.35).abs() < 0.01, "{} at {}", last.text, last.x);
    let joined: String = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
    assert!(joined.contains("wraps its words") || joined.contains("wraps"), "{joined}");
}

#[test]
fn spell_check_skips_formulas_with_raised_or_lowered_text() {
    if !pdfium_available() || pdf2word_core::edit::dictionaries().is_empty() {
        return;
    }
    // "mc" with a raised small 2, "H" "O" around a lowered 2, and a real mistake.
    let content = "BT /F1 12 Tf 72 700 Td (Energy is E = mc) Tj ET BT /F1 8 Tf 163.5 705 Td (2) Tj ET \
                   BT /F1 12 Tf 72 680 Td (Water is mostly hyd) Tj ET BT /F1 8 Tf 176.1 677 Td (2) Tj ET \
                   BT /F1 12 Tf 72 660 Td (You will recieve it soon.) Tj ET";
    let input = make_pdf("spell-formula.pdf", content, 0);
    let check = spell_check(&input, None, None, &[], None).unwrap();
    let words: Vec<&str> = check
        .misspellings
        .iter()
        .map(|m| m.found.found.as_str())
        .collect();
    assert!(words.contains(&"recieve"), "{words:?}");
    assert!(
        !words.contains(&"mc") && !words.contains(&"hyd"),
        "{words:?}"
    );
}

#[test]
fn speller_flags_typed_words_and_learns_new_ones() {
    use pdf2word_core::edit::Speller;
    if pdf2word_core::edit::dictionaries().is_empty() {
        return;
    }
    let words = tmp("personal-words.txt");
    let _ = std::fs::remove_file(&words);
    std::env::set_var("PDF2WORD_PERSONAL_WORDS", &words);
    let mut sp = Speller::new();
    let text = "We will recieve the Zorblat pakage on 3 May, see www.example.com.";
    let found: Vec<String> = sp.unknown_words(text, "en").into_iter().map(|(s, e)| text.chars().skip(s).take(e - s).collect()).collect();
    assert_eq!(found, ["recieve", "Zorblat", "pakage"]);
    assert!(sp.suggest("recieve", "en").iter().any(|w| w == "receive"));
    assert_eq!(sp.suggest("Teh", "en")[0], "The");
    assert_eq!(sp.suggest("reveiw", "en")[0], "review");
    sp.ignore("pakage");
    sp.add_to_dictionary("Zorblat").unwrap();
    assert_eq!(sp.unknown_words(text, "en"), [(8, 15)]);
    // A new session knows the added word, not the ignored one.
    let mut again = Speller::new();
    assert_eq!(again.unknown_words(text, "en").len(), 2);
    assert_eq!(std::fs::read_to_string(&words).unwrap().trim(), "Zorblat");
}

#[test]
fn restyling_to_a_missing_family_uses_its_metric_clone() {
    if !pdfium_available() || !std::path::Path::new("/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf").exists() {
        return;
    }
    let input = make_pdf("clone-family.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = item(&items, "Hello world");
    let out = tmp("clone-family-out.pdf");
    let change = StyleChange { family: Some("Times New Roman".into()), ..Default::default() };
    let report = apply_edits(&input, None, &[TextEdit::Restyle { page: 0, objects: hello.objects.clone(), text: None, change, fit: false }], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let h = after.iter().find(|i| i.text.contains("Hello")).unwrap();
    assert!(h.font.contains("Times") || h.font.contains("Serif") || h.font.contains("Tinos"), "{h:?} {:?}", report.notes);
    assert!(!report.notes.iter().any(|n| n.contains("not installed")), "{:?}", report.notes);
}

#[test]
fn superscripts_stay_in_their_line_and_list_items_are_paragraphs() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 16 Tf 72 720 Td (Key Points) Tj ET \
                   BT /F1 12 Tf 72 700 Td (- First point of the list) Tj ET \
                   BT /F1 12 Tf 72 684 Td (- Second point of the list) Tj ET \
                   BT /F1 12 Tf 72 650 Td (Energy is E = mc) Tj ET BT /F1 8 Tf 163.5 655 Td (2) Tj ET \
                   BT /F1 12 Tf 170 650 Td ( for more) Tj ET";
    let input = make_pdf("script-line.pdf", content, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let texts: Vec<&str> = pt.paragraphs.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(texts[0], "Key Points", "{texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("- First")) && texts.iter().any(|t| t.starts_with("- Second")), "{texts:?}");
    let line = texts.iter().find(|t| t.starts_with("Energy")).unwrap();
    assert!(line.contains("mc2") && line.ends_with("for more"), "one line with its superscript: {texts:?}");
    // Editing the line keeps the superscript small and raised.
    let out = tmp("script-line-out.pdf");
    let (n, _) = find_replace(&input, None, "more", "less", FindOptions::default(), &out, None).unwrap();
    assert_eq!(n, 1);
    let after = text_items(&out, None, 0, None).unwrap();
    let two = after.iter().find(|i| i.text == "2").expect("the superscript is still its own run");
    let energy = after.iter().find(|i| i.text.starts_with("Energy")).unwrap();
    assert!(two.size < 10.0 && two.baseline < energy.baseline, "{two:?} {energy:?}");
    assert!(after.iter().any(|i| i.text.contains("for less")), "{after:?}");
}

#[test]
fn a_heading_made_bigger_widens_to_its_column_and_pushes_whole_lines_down() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 12 Tf 72 720 Td (Key Points) Tj ET \
                   BT /F1 12 Tf 72 700 Td (- ) Tj ET BT /F1 12 Tf 90 700 Td (Revenue grew by twelve percent this quarter.) Tj ET \
                   BT /F1 12 Tf 72 670 Td (A body paragraph that is long enough to wrap over the) Tj ET \
                   BT /F1 12 Tf 72 656 Td (width of the column, so that the column is known.) Tj ET";
    let input = make_pdf("heading-grow.pdf", content, 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    let head = pt.paragraphs.iter().find(|p| p.text == "Key Points").unwrap();
    let objects: Vec<_> = head.items.iter().flat_map(|i| pt.items[*i].objects.clone()).collect();
    let spans = vec![StyledSpan { start: 0, end: 10, change: StyleChange { size: Some(24.0), ..Default::default() } }];
    let out = tmp("heading-grow-out.pdf");
    apply_edits(&input, None, &[TextEdit::Paragraph { page: 0, objects, text: "Key Points".into(), fit: false, push_down: true, flow: false, spans, format: ParagraphFormat::default() }], &out, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let h = after.iter().find(|i| i.text.contains("Key")).unwrap();
    assert!(h.text.contains("Key Points"), "one line: {after:?}");
    let marker = after.iter().find(|i| i.text.trim() == "-").unwrap();
    let rev = after.iter().find(|i| i.text.starts_with("Revenue")).unwrap();
    assert!((marker.baseline - rev.baseline).abs() < 0.005, "the line moved together: {marker:?} {rev:?}");
    assert!(rev.y > h.y + h.h, "below the bigger heading: {h:?} {rev:?}");
}

#[test]
fn dot_leaders_give_way_to_longer_text() {
    if !pdfium_available() {
        return;
    }
    let content = "BT /F1 12 Tf 72 700 Td (Coffee) Tj ET BT /F1 12 Tf 140 700 Td (. . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . .) Tj ET BT /F1 12 Tf 400 700 Td (40.00) Tj ET";
    let input = make_pdf("leaders.pdf", content, 0);
    let out = tmp("leaders-out.pdf");
    let (n, _) = find_replace(&input, None, "Coffee", "Iced coffee with cream", FindOptions::default(), &out, None).unwrap();
    assert_eq!(n, 1);
    let before = text_items(&input, None, 0, None).unwrap();
    let after = text_items(&out, None, 0, None).unwrap();
    let dots = |items: &[pdf2word_core::edit::TextItem]| items.iter().map(|i| i.text.matches('.').count()).sum::<usize>() - 1;
    // The longer entry takes the room of the first leader dots, at full
    // width (not condensed); the price stays.
    let entry = after.iter().find(|i| i.text.starts_with("Iced")).unwrap();
    assert!(entry.w > 0.15, "not condensed: {entry:?}");
    assert!(dots(&after) < dots(&before) - 5 && dots(&after) > 10, "{} → {after:?}", dots(&before));
    let right = |items: &[pdf2word_core::edit::TextItem]| items.iter().find(|i| i.text.ends_with("40.00")).map(|i| i.x + i.w).unwrap();
    assert!((right(&after) - right(&before)).abs() < 0.002, "the price stays: {after:?}");
    let lead = after.iter().find(|i| i.text.starts_with(". .")).unwrap_or_else(|| panic!("{after:?}"));
    assert!(lead.x >= entry.x + entry.w, "{entry:?} {lead:?}");
}

#[test]
fn tabs_in_new_text_go_to_their_stops_with_leaders() {
    use pdf2word_core::edit::{TabKind, TabStop};
    if !pdfium_available() {
        return;
    }
    assert_eq!(TabStop::parse_list("300r., 120 200d_"), vec![
        TabStop { pos: 120.0, kind: TabKind::Left, leader: None },
        TabStop { pos: 200.0, kind: TabKind::Decimal, leader: Some('_') },
        TabStop { pos: 300.0, kind: TabKind::Right, leader: Some('.') },
    ]);
    let input = make_pdf("tabs.pdf", "", 0);
    let out = tmp("tabs-out.pdf");
    let style = NewTextStyle { tabs: TabStop::parse_list("300r."), ..Default::default() };
    let edit = TextEdit::Insert { page: 0, x: 0.1, y: 0.1, text: "Coffee\t4.50\nIced tea with lemon\t12.00".into(), size: 12.0, color: [0, 0, 0], style };
    apply_edits(&input, None, &[edit], &out, None).unwrap();
    let pt = page_text(&out, None, 0, None).unwrap();
    let w = pt.width;
    // Each line reads as one run: entry, leaders, price.
    let line = |t: &str| pt.items.iter().find(|i| i.text.ends_with(t)).unwrap_or_else(|| panic!("{t} in {:?}", pt.items.iter().map(|i| &i.text).collect::<Vec<_>>()));
    let (a, b) = (line("4.50"), line("12.00"));
    let right = 0.1 * w + 300.0;
    assert!(((a.x + a.w) * w - right).abs() < 2.0 && ((b.x + b.w) * w - right).abs() < 2.0, "right edges on the stop: {a:?} {b:?}");
    assert!(a.text.contains("....") && b.text.contains("...."), "dot leaders on both lines");
}

#[test]
fn opentype_features_and_small_caps() {
    if !pdfium_available() {
        return;
    }
    // Kerning off makes "AVAV" wider; small capitals are capitals, smaller.
    let input = make_pdf("feat.pdf", "", 0);
    let out = tmp("feat-out.pdf");
    let ins = |y: f32, text: &str, style: NewTextStyle| TextEdit::Insert { page: 0, x: 0.1, y, text: text.into(), size: 20.0, color: [0, 0, 0], style };
    let edits = [
        ins(0.1, "AVAVAVAV", NewTextStyle::default()),
        ins(0.2, "WAVAWAVA", NewTextStyle { features: "-kern".into(), ..Default::default() }),
        ins(0.3, "Small Caps", NewTextStyle { small_caps: true, ..Default::default() }),
        ins(0.4, "SMALL CAPS", NewTextStyle::default()),
    ];
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let items = text_items(&out, None, 0, None).unwrap();
    let find = |t: &str| items.iter().find(|i| i.text.replace(' ', "") == t.replace(' ', "")).unwrap_or_else(|| panic!("{t} in {:?}", items.iter().map(|i| &i.text).collect::<Vec<_>>()));
    let (kerned, plain) = (find("AVAVAVAV"), find("WAVAWAVA"));
    assert!(plain.w > kerned.w * 1.01, "kerning off: {} vs {}", plain.w, kerned.w);
    let caps = items.iter().filter(|i| i.y > 0.28 && i.y < 0.36).map(|i| i.text.clone()).collect::<String>();
    assert_eq!(caps.replace(' ', ""), "SMALLCAPS");
    let small_w: f32 = items.iter().filter(|i| i.y > 0.28 && i.y < 0.36).map(|i| i.w).sum();
    let full = find("SMALL CAPS");
    assert!(small_w < full.w * 0.95, "small caps are smaller: {small_w} vs {}", full.w);

    // A run restyled with small caps.
    let input = make_pdf("feat2.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = item(&items, "Hello world");
    let out = tmp("feat2-out.pdf");
    let change = StyleChange { small_caps: Some(true), ..Default::default() };
    apply_edits(&input, None, &[TextEdit::Restyle { page: 0, objects: hello.objects.clone(), text: None, change, fit: false }], &out, None).unwrap();
    let text = page_text(&out, None, 0, None).unwrap().items.iter().map(|i| i.text.replace(' ', "")).collect::<String>();
    assert!(text.contains("HELLOWORLD"), "{text}");
}

/// A copy of `path` with its page twice.
fn two_pages(path: &Path, name: &str) -> PathBuf {
    let mut doc = Document::load(path).unwrap();
    let pages_id = doc.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
    let first = *doc.get_pages().get(&1).unwrap();
    let copy = doc.get_object(first).unwrap().clone();
    let second = doc.add_object(copy);
    let pages = doc.get_object_mut(pages_id).unwrap().as_dict_mut().unwrap();
    pages.set("Kids", vec![first.into(), second.into()]);
    pages.set("Count", 2);
    let out = tmp(name);
    doc.save(&out).unwrap();
    out
}

#[test]
fn stories_flow_through_linked_boxes_across_pages() {
    use pdf2word_core::edit::Frame;
    if !pdfium_available() {
        return;
    }
    let input = two_pages(&make_pdf("story1.pdf", "", 0), "story.pdf");
    let out = tmp("story-out.pdf");
    let words: Vec<String> = (1..=70).map(|i| format!("word{i}")).collect();
    let text = words.join(" ");
    let frames = vec![Frame { page: 0, x: 0.1, y: 0.1, w: 0.3, h: 0.1 }, Frame { page: 1, x: 0.5, y: 0.5, w: 0.4, h: 0.4 }];
    let story = |frames: Vec<Frame>| TextEdit::Story { frames, text: text.clone(), size: 12.0, color: [0, 0, 0], style: NewTextStyle::default() };
    let report = apply_edits(&input, None, &[story(frames.clone())], &out, None).unwrap();
    assert!(report.notes.iter().all(|n| !n.contains("did not fit")), "{:?}", report.notes);
    let got = |page: usize| -> Vec<TextItem> { text_items(&out, None, page, None).unwrap() };
    let (p0, p1) = (got(0), got(1));
    // Each box holds its lines; together they read as the text.
    for (items, f) in [(&p0, frames[0]), (&p1, frames[1])] {
        assert!(!items.is_empty());
        for i in items.iter() {
            assert!(i.x >= f.x - 0.005 && i.x + i.w <= f.x + f.w + 0.005 && i.y >= f.y - 0.005 && i.y + i.h <= f.y + f.h + 0.005, "{i:?} outside {f:?}");
        }
    }
    let joined = |items: &[TextItem]| items.iter().map(|i| i.text.trim().to_string()).collect::<Vec<_>>().join(" ");
    assert_eq!(format!("{} {}", joined(&p0), joined(&p1)), text);
    assert_eq!(p0.len(), 5, "five lines fit the first box");

    // Justified: the lines of the first box (all inside the paragraph) reach its right edge.
    let justified = TextEdit::Story { frames: frames.clone(), text: text.clone(), size: 12.0, color: [0, 0, 0], style: NewTextStyle { align: Some(pdf2word_core::edit::Align::Justify), ..Default::default() } };
    apply_edits(&input, None, &[justified], &out, None).unwrap();
    let p0 = got(0);
    let mut rights: std::collections::BTreeMap<i32, f32> = std::collections::BTreeMap::new();
    for i in &p0 {
        let r = rights.entry((i.y * 1000.0) as i32).or_insert(0.0);
        *r = r.max(i.x + i.w);
    }
    assert_eq!(rights.len(), 5);
    for r in rights.values() {
        assert!((r - (frames[0].x + frames[0].w)).abs() < 0.01, "justified line ends at {r}");
    }

    // Boxes too small: what is left over is reported.
    let small = vec![Frame { page: 0, x: 0.1, y: 0.1, w: 0.3, h: 0.05 }];
    let report = apply_edits(&input, None, &[story(small)], &out, None).unwrap();
    assert!(report.notes.iter().any(|n| n.contains("did not fit")), "{:?}", report.notes);
}

/// The page's pixel at (fx, fy), fractions of the displayed page.
fn page_pixel(path: &Path, fx: f32, fy: f32) -> [u8; 3] {
    use pdfium_render::prelude::PdfRenderConfig;
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(path, None).unwrap();
    let page = doc.pages().get(0).unwrap();
    let img = page.render_with_config(&PdfRenderConfig::new().set_target_width(612)).unwrap().as_image().unwrap().to_rgb8();
    let x = ((img.width() as f32 * fx) as u32).min(img.width() - 1);
    let y = ((img.height() as f32 * fy) as u32).min(img.height() - 1);
    img.get_pixel(x, y).0
}

#[test]
fn pictures_are_cropped_turned_mirrored_and_faded() {
    if !pdfium_available() {
        return;
    }
    // A red picture on a blank page, 0.2 by 0.1 of the page at (0.4, 0.4).
    let png = tmp("red2.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0])).save(&png).unwrap();
    let input = tmp("pics2.pdf");
    apply_edits(&make_pdf("pics2-blank.pdf", "", 0), None, &[TextEdit::InsertImage { page: 0, x: 0.4, y: 0.4, w: 0.2, h: 0.1, file: png }], &input, None).unwrap();
    let im = page_text(&input, None, 0, None).unwrap().images[0].clone();
    let edit = |change: ImageChange, name: &str| {
        let out = tmp(name);
        apply_edits(&input, None, &[TextEdit::Image { page: 0, path: im.path.clone(), change }], &out, None).unwrap();
        out
    };
    assert_eq!(page_pixel(&input, 0.42, 0.45), [255, 0, 0]);

    // Crop: the left half is gone, the right half stays.
    let out = edit(ImageChange::Crop { left: 0.5, top: 0.0, right: 0.0, bottom: 0.0 }, "pics2-crop.pdf");
    assert_eq!(page_pixel(&out, 0.42, 0.45), [255, 255, 255]);
    assert_eq!(page_pixel(&out, 0.55, 0.45), [255, 0, 0]);

    // A quarter turn about the middle: 0.2 wide becomes 0.2·612 tall.
    let out = edit(ImageChange::Rotate { quarters: 1 }, "pics2-rot.pdf");
    let r = &page_text(&out, None, 0, None).unwrap().images[0];
    assert!((r.w * 612.0 - im.h * 792.0).abs() < 1.0 && (r.h * 792.0 - im.w * 612.0).abs() < 1.0, "{r:?} from {im:?}");
    assert!(((r.x + r.w / 2.0) - (im.x + im.w / 2.0)).abs() < 0.002 && ((r.y + r.h / 2.0) - (im.y + im.h / 2.0)).abs() < 0.002);

    // Mirrored: same box.
    let out = edit(ImageChange::Flip { vertical: false }, "pics2-flip.pdf");
    let r = &page_text(&out, None, 0, None).unwrap().images[0];
    assert!((r.x - im.x).abs() < 0.002 && (r.w - im.w).abs() < 0.002, "{r:?}");
    assert!(page_content(&out).contains("cm"), "drawn through a new matrix");

    // Half see-through: red over white is pink.
    let out = edit(ImageChange::Opacity { value: 0.5 }, "pics2-fade.pdf");
    let p = page_pixel(&out, 0.5, 0.45);
    assert!(p[0] > 240 && (110..150).contains(&p[1]), "{p:?}");
}

#[test]
fn shapes_are_listed_restyled_moved_deleted_and_drawn() {
    use pdf2word_core::edit::{ShapeChange, ShapeKind};
    if !pdfium_available() {
        return;
    }
    // A red line and a blue box.
    let input = make_pdf("shapes.pdf", "1 0 0 RG 2 w 100 600 m 300 600 l S 0 0 1 rg 100 300 200 100 re f", 0);
    let pt = page_text(&input, None, 0, None).unwrap();
    assert_eq!(pt.shapes.len(), 2, "{:?}", pt.shapes);
    let line = pt.shapes.iter().find(|s| s.stroke == Some([255, 0, 0])).unwrap().clone();
    let bx = pt.shapes.iter().find(|s| s.fill == Some([0, 0, 255])).unwrap().clone();
    assert!((line.line_width - 2.0).abs() < 0.1, "{line:?}");
    let inside = (bx.x + bx.w / 2.0, bx.y + bx.h / 2.0);
    assert_eq!(page_pixel(&input, inside.0, inside.1), [0, 0, 255]);

    // Box: green with a black outline, then moved.
    let out = tmp("shapes-style.pdf");
    let style = ShapeChange::Style { fill: Some(Some([0, 160, 0])), stroke: Some(Some([0, 0, 0])), line_width: Some(3.0) };
    apply_edits(&input, None, &[TextEdit::Shape { page: 0, path: bx.path.clone(), change: style }], &out, None).unwrap();
    assert_eq!(page_pixel(&out, inside.0, inside.1), [0, 160, 0]);
    let after = page_text(&out, None, 0, None).unwrap();
    let s = after.shapes.iter().find(|s| s.fill == Some([0, 160, 0])).unwrap();
    assert_eq!(s.stroke, Some([0, 0, 0]));
    // The line kept its look.
    assert!(after.shapes.iter().any(|s| s.stroke == Some([255, 0, 0])));

    let out = tmp("shapes-move.pdf");
    let edits = [
        TextEdit::Shape { page: 0, path: bx.path.clone(), change: ShapeChange::Move { dx: 0.3, dy: 0.0 } },
        TextEdit::Shape { page: 0, path: line.path.clone(), change: ShapeChange::Delete },
    ];
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    assert_eq!(after.shapes.len(), 1);
    assert!((after.shapes[0].x - bx.x - 0.3).abs() < 0.003, "{:?}", after.shapes[0]);
    assert_eq!(page_pixel(&out, inside.0, inside.1), [255, 255, 255]);

    // New shapes.
    let out = tmp("shapes-new.pdf");
    let shape = |kind, y: f32| TextEdit::InsertShape { page: 0, kind, x: 0.1, y, w: 0.2, h: 0.1, fill: Some([200, 0, 0]), stroke: None, line_width: 2.0 };
    apply_edits(&input, None, &[shape(ShapeKind::Rectangle, 0.05), shape(ShapeKind::Ellipse, 0.2), shape(ShapeKind::Arrow, 0.6)], &out, None).unwrap();
    let after = page_text(&out, None, 0, None).unwrap();
    assert!(after.shapes.len() >= 5, "{:?}", after.shapes);
    assert_eq!(page_pixel(&out, 0.2, 0.1), [200, 0, 0]);
    assert_eq!(page_pixel(&out, 0.2, 0.25), [200, 0, 0]);
    assert_eq!(page_pixel(&out, 0.11, 0.21), [255, 255, 255], "outside the ellipse");
}

#[test]
fn links_are_added_sent_elsewhere_and_removed() {
    use pdf2word_core::edit::{page_links, LinkChange, LinkTarget};
    if !pdfium_available() {
        return;
    }
    let input = two_pages(&make_pdf("links1.pdf", LINES, 0), "links.pdf");
    assert!(page_links(&input, None, 0).unwrap().is_empty());
    let hello = item(&text_items(&input, None, 0, None).unwrap(), "Hello world").clone();
    let out = tmp("links-out.pdf");
    let add = |target| TextEdit::Link { page: 0, change: LinkChange::Add { x: hello.x, y: hello.y, w: hello.w, h: hello.h, target } };
    let edits = [add(LinkTarget::Uri("https://example.com/".into())), add(LinkTarget::Page { page: 1, y: Some(0.25) })];
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let links = page_links(&out, None, 0).unwrap();
    assert_eq!(links.len(), 2);
    assert!((links[0].x - hello.x).abs() < 0.002 && (links[0].w - hello.w).abs() < 0.002 && (links[0].y - hello.y).abs() < 0.002, "{:?} {hello:?}", links[0]);
    assert_eq!(links[0].target, LinkTarget::Uri("https://example.com/".into()));
    match &links[1].target {
        LinkTarget::Page { page: 1, y: Some(y) } => assert!((y - 0.25).abs() < 0.002, "{y}"),
        t => panic!("{t:?}"),
    }
    // PDFium sees the web link too.
    {
        let pdfium = pdf2word_core::load_pdfium(None).unwrap();
        let doc = pdfium.load_pdf_from_file(&out, None).unwrap();
        let page = doc.pages().get(0).unwrap();
        let uris: Vec<String> = page.links().iter().filter_map(|l| l.action().and_then(|a| a.as_uri_action().and_then(|u| u.uri().ok()))).collect();
        assert_eq!(uris, vec!["https://example.com/".to_string()]);
    }

    // Sent elsewhere, then the first removed.
    let out2 = tmp("links-out2.pdf");
    let edits = [TextEdit::Link { page: 0, change: LinkChange::Target { annot: links[1].annot, target: LinkTarget::Uri("mailto:someone@example.com".into()) } }];
    apply_edits(&out, None, &edits, &out2, None).unwrap();
    let out3 = tmp("links-out3.pdf");
    apply_edits(&out2, None, &[TextEdit::Link { page: 0, change: LinkChange::Delete { annot: links[0].annot } }], &out3, None).unwrap();
    let left = page_links(&out3, None, 0).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].target, LinkTarget::Uri("mailto:someone@example.com".into()));
}

#[test]
fn page_numbers_bates_numbers_and_watermarks() {
    use pdf2word_core::edit::{page_mark_edits, Bates, PageMarks, Watermark};
    if !pdfium_available() {
        return;
    }
    let input = two_pages(&make_pdf("marks1.pdf", LINES, 0), "marks.pdf");
    let marks = PageMarks {
        footer: ["".into(), "Page {page} of {pages}".into(), "".into()],
        header: ["{file}".into(), "".into(), "{bates}".into()],
        size: 10.0,
        margin: 36.0,
        bates: Some(Bates { prefix: "ABC".into(), suffix: String::new(), start: 7, digits: 6 }),
        watermark: Some(Watermark { text: "DRAFT".into(), size: 90.0, color: [200, 0, 0], opacity: 0.3, angle: 45.0, behind: true }),
        file_name: "report.pdf".into(),
        ..Default::default()
    };
    let edits = page_mark_edits(2, &marks);
    assert_eq!(edits.len(), 8);
    let out = tmp("marks-out.pdf");
    apply_edits(&input, None, &edits, &out, None).unwrap();
    for (page, number, bates) in [(0, "Page 1 of 2", "ABC000007"), (1, "Page 2 of 2", "ABC000008")] {
        let items = text_items(&out, None, page, None).unwrap();
        let find = |t: &str| items.iter().find(|i| i.text.trim() == t).unwrap_or_else(|| panic!("{t} on page {page}: {:?}", texts(&items))).clone();
        let footer = find(number);
        assert!(((footer.x + footer.w / 2.0) - 0.5).abs() < 0.01 && ((footer.y + footer.h) - (1.0 - 36.0 / 792.0)).abs() < 0.01, "{footer:?}");
        let b = find(bates);
        assert!(((b.x + b.w) - (1.0 - 36.0 / 612.0)).abs() < 0.005 && b.y < 0.07, "{b:?}");
        find("report.pdf");
        // The page's own text is still there.
        find("Hello world");
    }
    // The watermark is behind, see-through and marked as an artifact.
    let content = page_content(&out);
    assert!(content.trim_start().starts_with("/Artifact <</Type /Pagination>> BDC"), "{content}");
    let p = page_pixel(&out, 0.5, 0.5);
    assert!(p[0] > 230 && p[1] > 150 && p[1] < 235, "a light red: {p:?}");

    // On a page shown turned, the footer is at the bottom of what is shown.
    let turned = make_pdf("marks-rot.pdf", LINES, 90);
    let marks = PageMarks { footer: ["".into(), "".into(), "Page {page}".into()], margin: 36.0, ..Default::default() };
    let out = tmp("marks-rot-out.pdf");
    apply_edits(&turned, None, &page_mark_edits(1, &marks), &out, None).unwrap();
    let items = text_items(&out, None, 0, None).unwrap();
    let f = items.iter().find(|i| i.text.trim() == "Page 1").unwrap_or_else(|| panic!("{:?}", texts(&items)));
    assert!(((f.x + f.w) - (1.0 - 36.0 / 792.0)).abs() < 0.01 && ((f.y + f.h) - (1.0 - 36.0 / 612.0)).abs() < 0.01 && f.w > f.h, "{f:?}");
}

#[test]
fn comments_are_added_answered_marked_summarised_and_removed() {
    use pdf2word_core::edit::{comment_summary, page_comments, CommentChange, CommentKind, MarkupKind, ReviewState};
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("comments.pdf", LINES, 0);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = items.iter().find(|i| i.text.contains("Hello")).unwrap().clone();
    let second = items.iter().find(|i| i.text.contains("Second")).unwrap().clone();
    let c = |change| TextEdit::Comment { page: 0, change };
    let step1 = tmp("comments-1.pdf");
    apply_edits(
        &input,
        None,
        &[
            c(CommentChange::Note { x: 0.6, y: 0.1, text: "Check this figure".into(), author: "Ann".into(), color: [255, 220, 0] }),
            c(CommentChange::Markup { kind: MarkupKind::Highlight, boxes: vec![[hello.x, hello.y, hello.w, hello.h]], text: "Nice".into(), author: "Bob".into(), color: [255, 230, 0] }),
            c(CommentChange::Markup { kind: MarkupKind::StrikeOut, boxes: vec![[second.x, second.y, second.w, second.h]], text: String::new(), author: "Bob".into(), color: [220, 0, 0] }),
        ],
        &step1,
        None,
    )
    .unwrap();
    let list = page_comments(&step1, None, Some(0)).unwrap();
    assert_eq!(list.len(), 3, "{list:?}");
    let note = list.iter().find(|c| c.kind == CommentKind::Note).unwrap();
    assert_eq!((note.author.as_str(), note.text.as_str()), ("Ann", "Check this figure"));
    assert!((note.x - 0.6).abs() < 0.002 && (note.y - 0.1).abs() < 0.002, "{note:?}");
    assert!(!note.modified.is_empty());
    let hl = list.iter().find(|c| c.kind == CommentKind::Highlight).unwrap();
    assert!((hl.x - hello.x).abs() < 0.01 && (hl.y - hello.y).abs() < 0.01, "{hl:?} {hello:?}");
    // The highlight shows under the words; the text is still there.
    let yellow = (0..20).map(|k| page_pixel(&step1, hello.x + hello.w * (k as f32 + 0.5) / 20.0, hello.y + hello.h * 0.15)).filter(|p| p[0] > 200 && p[1] > 180 && p[2] < 120).count();
    assert!(yellow > 5, "{yellow} yellow samples");
    assert!(text_items(&step1, None, 0, None).unwrap().iter().any(|i| i.text.contains("Hello")));
    // The strike-out is drawn through the middle of the line.
    let red = (0..20).map(|k| page_pixel(&step1, second.x + second.w * (k as f32 + 0.5) / 20.0, second.y + second.h * 0.55)).filter(|p| p[0] > 150 && p[1] < 100).count();
    assert!(red > 0, "the line is struck out");

    let (note_i, hl_i) = (note.annot, hl.annot);
    let step2 = tmp("comments-2.pdf");
    apply_edits(
        &step1,
        None,
        &[
            c(CommentChange::Reply { annot: note_i, text: "Fixed in the next draft".into(), author: "Cal".into() }),
            c(CommentChange::State { annot: note_i, state: ReviewState::Accepted, author: "Ann".into() }),
            c(CommentChange::Text { annot: hl_i, text: "Very nice".into() }),
            c(CommentChange::Color { annot: hl_i, color: [120, 220, 255] }),
        ],
        &step2,
        None,
    )
    .unwrap();
    let list = page_comments(&step2, None, Some(0)).unwrap();
    let note = list.iter().find(|c| c.annot == note_i).unwrap();
    assert_eq!(note.state, Some((ReviewState::Accepted, "Ann".into())));
    let reply = list.iter().find(|c| c.reply_to == Some(note_i)).unwrap();
    assert_eq!((reply.author.as_str(), reply.text.as_str()), ("Cal", "Fixed in the next draft"));
    let hl = list.iter().find(|c| c.annot == hl_i).unwrap();
    assert_eq!((hl.text.as_str(), hl.color), ("Very nice", Some([120, 220, 255])));
    let blue = (0..20).map(|k| page_pixel(&step2, hello.x + hello.w * (k as f32 + 0.5) / 20.0, hello.y + hello.h * 0.15)).filter(|p| p[2] > 200 && p[0] < 180).count();
    assert!(blue > 5, "the highlight is recoloured");

    let summary = comment_summary(&step2, None).unwrap();
    for want in ["3 comments", "Page 1", "Note — Ann", "[Accepted by Ann]", "Check this figure", "↳ Cal", "Fixed in the next draft", "Highlight — Bob", "Very nice", "Strike-out — Bob"] {
        assert!(summary.contains(want), "{want} in:\n{summary}");
    }

    // Removing the note takes its answer, state and pop-up with it.
    let step3 = tmp("comments-3.pdf");
    apply_edits(&step2, None, &[c(CommentChange::Delete { annot: note_i })], &step3, None).unwrap();
    let list = page_comments(&step3, None, Some(0)).unwrap();
    assert_eq!(list.len(), 2, "{list:?}");
    assert!(list.iter().all(|c| c.kind != CommentKind::Note && c.reply_to.is_none()));
    let doc = lopdf::Document::load(&step3).unwrap();
    let page = doc.get_pages().into_values().next().unwrap();
    let annots = doc.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap().len();
    assert_eq!(annots, 2, "no pop-up is left behind");
}

#[test]
fn markup_follows_text_on_turned_pages() {
    use pdf2word_core::edit::{page_comments, CommentChange, MarkupKind};
    if !pdfium_available() {
        return;
    }
    let input = make_pdf("comments-rot.pdf", LINES, 90);
    let items = text_items(&input, None, 0, None).unwrap();
    let hello = items.iter().find(|i| i.text.contains("Hello")).unwrap().clone();
    let out = tmp("comments-rot-out.pdf");
    let change = CommentChange::Markup { kind: MarkupKind::Underline, boxes: vec![[hello.x, hello.y, hello.w, hello.h]], text: String::new(), author: String::new(), color: [0, 0, 255] };
    apply_edits(&input, None, &[TextEdit::Comment { page: 0, change }], &out, None).unwrap();
    let c = &page_comments(&out, None, Some(0)).unwrap()[0];
    assert!((c.x - hello.x).abs() < 0.01 && (c.y - hello.y).abs() < 0.01 && (c.w - hello.w).abs() < 0.01, "{c:?} {hello:?}");
    // The underline runs along the bottom of the words as they are shown.
    let blue = (0..20).map(|k| page_pixel(&out, hello.x + hello.w * (k as f32 + 0.5) / 20.0, hello.y + hello.h * 0.92)).filter(|p| p[2] > 150 && p[0] < 120).count();
    assert!(blue > 10, "{blue} blue samples");
}

#[test]
fn edit_trials_pass_on_fixtures() {
    if !pdfium_available() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for name in ["report.pdf", "twocol.pdf", "rtl-office.pdf", "rotated.pdf"] {
        let work = tmp(&format!("trials-{name}"));
        let trials = pdf2word_core::edit::edit_trials(&dir.join(name), None, &work, None).unwrap();
        assert!(trials.len() >= 8, "{name}: {} trials", trials.len());
        for t in &trials {
            assert!(t.passed(), "{name} {}: score {} text_ok {} {} {:?}", t.name, t.score, t.text_ok, t.error, t.notes);
        }
    }
}

#[test]
fn comparing_finds_changed_words_pictures_and_pages() {
    use pdf2word_core::edit::{compare_pdfs, mark_changes, page_comments, ChangeKind, CommentKind, ShapeKind};
    use pdf2word_core::pages::{apply_page_ops, PageOp};
    if !pdfium_available() {
        return;
    }
    let old = fixture("report.pdf");
    let pt = page_text(&old, None, 0, None).unwrap();
    let line = pt.items.iter().filter(|i| i.text.split_whitespace().count() >= 4).max_by_key(|i| i.text.len()).unwrap().clone();
    let word = line.text.split_whitespace().filter(|w| w.len() >= 4 && w.chars().all(char::is_alphabetic)).max_by_key(|w| w.len()).unwrap().to_string();
    let edited = tmp("cmp-edited.pdf");
    let edits = vec![
        TextEdit::Replace { page: 0, objects: line.objects.clone(), text: line.text.replacen(&word, "zebra", 1), fit: true },
        TextEdit::InsertShape { page: 0, kind: ShapeKind::Rectangle, x: 0.7, y: 0.9, w: 0.1, h: 0.04, fill: Some([200, 0, 0]), stroke: None, line_width: 1.0 },
    ];
    apply_edits(&old, None, &edits, &edited, None).unwrap();
    let new = tmp("cmp-new.pdf");
    apply_page_ops(&edited, None, &[PageOp::InsertBlank { at: 1 }], &new).unwrap();

    // The same file: nothing.
    let same = compare_pdfs(&old, None, &old, None, None).unwrap();
    assert_eq!(same.change_count(), 0, "{}", same.report());

    let cmp = compare_pdfs(&old, None, &new, None, None).unwrap();
    assert_eq!(cmp.new_pages, cmp.old_pages + 1);
    let first = &cmp.pages[0];
    assert_eq!((first.old_page, first.new_page), (Some(0), Some(0)));
    let replaced: Vec<_> = first.changes.iter().filter(|c| c.kind == ChangeKind::Replaced).collect();
    assert_eq!(replaced.len(), 1, "{}", cmp.report());
    assert_eq!((replaced[0].old_text.as_str(), replaced[0].new_text.as_str()), (word.as_str(), "zebra"));
    // Its box is on the edited line.
    let b = replaced[0].new_boxes[0];
    assert!(b[1] < line.y + line.h && b[1] + b[3] > line.y, "{b:?} {line:?}");
    let pictures: Vec<_> = first.changes.iter().filter(|c| c.kind == ChangeKind::Graphics).collect();
    assert_eq!(pictures.len(), 1, "{}", cmp.report());
    let g = pictures[0].new_boxes[0];
    assert!(g[0] < 0.72 && g[0] + g[2] > 0.78 && g[1] < 0.92 && g[1] + g[3] > 0.92, "{g:?}");
    assert_eq!(first.changes.len(), 2, "{}", cmp.report());
    // The blank page is new, and the rest pair up without changes.
    assert!(cmp.pages.iter().any(|p| p.old_page.is_none() && p.new_page == Some(1) && p.changes[0].kind == ChangeKind::PageAdded), "{}", cmp.report());
    assert_eq!(cmp.change_count(), 3, "{}", cmp.report());
    assert!(cmp.report().contains("→ “zebra”"), "{}", cmp.report());

    // Marked up as comments in a copy of the newer file.
    let marked = tmp("cmp-marked.pdf");
    assert_eq!(mark_changes(&new, None, &cmp, &marked, None).unwrap(), 3);
    let comments = page_comments(&marked, None, Some(0)).unwrap();
    assert!(comments.iter().any(|c| c.kind == CommentKind::Highlight && c.text == format!("Was: {word}")), "{comments:?}");
    assert!(comments.iter().any(|c| c.kind == CommentKind::Note && c.text.contains("picture")), "{comments:?}");
    assert!(page_comments(&marked, None, Some(1)).unwrap().iter().any(|c| c.text == "This page is new"));
    // Removed pages are found the other way round.
    let back = compare_pdfs(&new, None, &old, None, None).unwrap();
    assert!(back.pages.iter().any(|p| p.new_page.is_none() && p.changes[0].kind == ChangeKind::PageRemoved), "{}", back.report());
}

#[test]
fn untagged_pdfs_are_tagged_and_tags_edited() {
    use pdf2word_core::edit::{accessibility, apply_access, auto_tag, AccessChange, Severity};
    if !pdfium_available() {
        return;
    }
    let input = fixture("report.pdf");
    let before = accessibility(&input, None, None).unwrap();
    assert!(!before.tagged && before.elements.is_empty());
    assert!(before.issues.iter().any(|i| i.severity == Severity::Error && i.message.contains("not tagged")));

    let tagged = tmp("access-tagged.pdf");
    let r = auto_tag(&input, None, Some("en-GB"), &tagged, None).unwrap();
    assert!(r.paragraphs > 5 && r.headings >= 2 && r.tables == 1 && r.figures == 2 && r.lists >= 1, "{r:?}");
    let info = accessibility(&tagged, None, None).unwrap();
    assert!(info.tagged);
    assert_eq!(info.lang, "en-GB");
    // All the text is in the tags, in reading order, and nothing moved.
    assert!(!info.issues.iter().any(|i| i.message.contains("not in the tags")), "{}", info.report());
    let blocks: Vec<_> = info.elements.iter().filter(|e| e.block).collect();
    let title = blocks.iter().position(|e| e.text.contains("Quarterly Business Report")).unwrap();
    let summary = blocks.iter().position(|e| e.text.contains("Executive Summary")).unwrap();
    assert!(title < summary);
    assert!(blocks[title].role.starts_with('H') && blocks[summary].role.starts_with('H'), "{:?} {:?}", blocks[title].role, blocks[summary].role);
    assert!(info.elements.iter().any(|e| e.role == "TH" && !e.text.is_empty()), "header cells");
    assert!(info.elements.iter().any(|e| e.role == "LBody" && e.text.contains("Revenue grew")));
    assert!(info.elements.iter().any(|e| e.role == "Caption" && e.text.starts_with("Figure 1")));
    // The logo, and the chart on page 2 (its labels with it).
    let chart = info.elements.iter().find(|e| e.role == "Figure" && e.page() == Some(1)).unwrap();
    assert!(chart.text.contains("Q1") && chart.text.contains("40"), "{}", chart.text);
    assert!(!info.elements.iter().any(|e| e.role == "P" && e.text == "Q1"));
    let figure = info.elements.iter().find(|e| e.role == "Figure").unwrap();
    assert!(!figure.boxes.is_empty());
    assert!(info.issues.iter().any(|i| i.elem == Some(figure.id) && i.message.contains("alternative text")));
    // Footer text and page numbers are artifacts, not tags.
    assert!(!info.elements.iter().any(|e| e.text.contains("Confidential")), "{}", info.report());
    let page = page_text(&tagged, None, 0, None).unwrap();
    let orig = page_text(&input, None, 0, None).unwrap();
    assert_eq!(texts(&page.items), texts(&orig.items));

    // Alt text, a role, the reading order, title and language.
    let p = info.elements.iter().find(|e| e.block && e.role == "P" && e.page() == Some(0)).unwrap();
    let next = blocks.iter().skip_while(|e| e.id != p.id).nth(1).unwrap();
    let edited = tmp("access-edited.pdf");
    let changes = vec![
        AccessChange::Alt { elem: figure.id, text: "Company logo".into() },
        AccessChange::Role { elem: p.id, role: "BlockQuote".into() },
        AccessChange::Move { elem: p.id, target: next.id, after: true },
        AccessChange::Title("Quarterly report, third quarter".into()),
        AccessChange::Language("de-DE".into()),
    ];
    apply_access(&tagged, None, &changes, &edited).unwrap();
    let after = accessibility(&edited, None, None).unwrap();
    assert_eq!(after.title, "Quarterly report, third quarter");
    assert_eq!(after.lang, "de-DE");
    assert!(after.display_title);
    assert!(after.elements.iter().any(|e| e.role == "Figure" && e.alt.as_deref() == Some("Company logo")));
    assert_eq!(after.issues.iter().filter(|i| i.message.contains("alternative text")).count(), 1, "only the chart: {}", after.report());
    let b: Vec<_> = after.elements.iter().filter(|e| e.block).collect();
    let moved = b.iter().position(|e| e.role == "BlockQuote" && e.text == p.text).expect("the paragraph keeps its text");
    assert_eq!(b[moved - 1].text, next.text, "moved after the next block");
    assert!(auto_tag(&tagged, None, None, &tmp("again.pdf"), None).is_err(), "already tagged");
}

/// Text inside a form inside a form, and a form shown on two pages: all
/// of it ends up in the tags (the repeat as an artifact), and the pages
/// look the same.
#[test]
fn text_in_nested_and_repeated_forms_is_tagged() {
    use lopdf::ObjectId;
    use pdf2word_core::edit::{accessibility, auto_tag, compare_pdfs};
    if !pdfium_available() {
        return;
    }
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let form = |doc: &mut Document, content: &str, xobjects: lopdf::Dictionary| -> ObjectId {
        doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id }, "XObject" => xobjects },
            },
            content.as_bytes().to_vec(),
        ))
    };
    let inner = form(&mut doc, "BT /F1 12 Tf 72 500 Td (Text in a form inside a form) Tj ET", lopdf::Dictionary::new());
    let outer = form(&mut doc, "q /Inner Do Q BT /F1 12 Tf 72 560 Td (Text in the outer form) Tj ET", dictionary! { "Inner" => inner });
    let shared = form(&mut doc, "BT /F1 12 Tf 72 600 Td (A note shown on both pages) Tj ET", lopdf::Dictionary::new());
    let mut kids = Vec::new();
    for (content, xobjects) in [
        ("/Shared Do BT /F1 12 Tf 72 650 Td (Body text on the first page) Tj ET /Outer Do", dictionary! { "Shared" => shared, "Outer" => outer }),
        ("/Shared Do BT /F1 12 Tf 72 650 Td (Body text on the second page) Tj ET", dictionary! { "Shared" => shared }),
    ] {
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
        kids.push(Object::from(doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id }, "XObject" => xobjects },
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        })));
    }
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let input = tmp("nested-forms.pdf");
    doc.save(&input).unwrap();

    let tagged = tmp("nested-forms-tagged.pdf");
    let r = auto_tag(&input, None, Some("en"), &tagged, None).unwrap();
    assert_eq!(r.skipped, 0, "{r:?}");
    let info = accessibility(&tagged, None, None).unwrap();
    let all: Vec<&str> = info.elements.iter().map(|e| e.text.as_str()).collect();
    let text = all.join(" | ");
    for t in ["Body text on the first page", "Text in the outer form", "Text in a form inside a form", "Body text on the second page"] {
        assert!(text.contains(t), "{t:?} not tagged: {text}");
    }
    // The note is tagged once; its showing on page 2 is a repeat.
    assert_eq!(text.matches("A note shown on both pages").count(), 1, "{text}");
    assert!(!info.issues.iter().any(|i| i.message.contains("not in the tags") || i.message.contains("untagged")), "{}", info.report());
    assert_eq!(compare_pdfs(&input, None, &tagged, None, None).unwrap().change_count(), 0);
}

#[test]
fn scans_get_an_invisible_text_layer() {
    use pdf2word_core::edit::{find_text, make_searchable, SearchableOptions};
    use pdf2word_core::scan;
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    // A scan of report.pdf: the first page upright, the second sideways and
    // a little crooked.
    let dpi = 150.0;
    let (upright, sideways, words_at) = {
        let pdfium = pdf2word_core::load_pdfium(None).unwrap();
        let doc = pdfium.load_pdf_from_file(&fixture("report.pdf"), None).unwrap();
        let p1 = pdf2word_core::extract::render_page(&doc.pages().get(0).unwrap(), dpi).unwrap();
        let p2 = pdf2word_core::extract::render_page(&doc.pages().get(1).unwrap(), dpi).unwrap();
        let p2 = scan::rotate(&scan::quarter_turn(&p2, 1), 1.5);
        (p1, p2, text_items(&fixture("report.pdf"), None, 1, None).unwrap())
    };
    let input = tmp("scan.pdf");
    scan::image_pdf(&[(upright, dpi), (sideways, dpi)], &input).unwrap();
    assert!(page_text(&input, None, 0, None).unwrap().items.is_empty());
    let out = tmp("scan-searchable.pdf");
    let opts = SearchableOptions { language: "eng".into(), threads: Some(2), ..Default::default() };
    let mut steps = Vec::new();
    let report = make_searchable(&input, None, &out, &opts, None, &mut |d, n| steps.push((d, n))).unwrap();
    assert_eq!(report.pages, vec![1, 2], "{report:?}");
    assert!(report.words > 60, "{report:?}");
    assert_eq!(steps.last(), Some(&(2, 2)));

    // The text can be found, and it is invisible.
    let items = text_items(&out, None, 0, None).unwrap();
    let all = texts(&items).join(" ");
    assert!(all.contains("Executive Summary"), "{all}");
    assert!(items.iter().all(|i| i.invisible), "{items:?}");
    // On the word in the picture: where report.pdf has it.
    let original = text_items(&fixture("report.pdf"), None, 0, None).unwrap();
    let want = original.iter().find(|i| i.text.contains("Executive Summary")).unwrap();
    let got = items.iter().find(|i| i.text.contains("Executive")).unwrap();
    assert!((got.x - want.x).abs() < 0.01 && (got.y - want.y).abs() < 0.015, "{got:?} vs {want:?}");
    assert!((got.baseline - want.baseline).abs() < 0.01, "{got:?} vs {want:?}");
    let hits = find_text(&out, None, "Revenue", FindOptions::default(), None).unwrap();
    assert!(hits.iter().any(|m| m.page == 0), "{hits:?}");
    // Words come out apart, and lines whole.
    assert!(all.contains("Prepared for the board of directors"), "{all}");
    assert!(all.contains("Layout preservation means that paragraphs keep their alignment, indentation and spacing, that fonts"), "{all}");

    // On the sideways page the words run up the page, over the picture's words.
    let side = text_items(&out, None, 1, None).unwrap();
    let outlook = side.iter().find(|i| i.text.contains("Outlook")).unwrap_or_else(|| panic!("{:?}", texts(&side)));
    assert_eq!(outlook.text, "3. Outlook");
    assert!((outlook.size - 17.0).abs() < 1.5, "{outlook:?}");
    assert!(outlook.h > outlook.w, "{outlook:?}");
    // Where the word is in the turned picture: (x, y) of the upright page
    // goes to (y, 1 - x) in the sideways one (fractions), give or take the
    // slant.
    let o = words_at.iter().find(|i| i.text.contains("Outlook")).unwrap();
    let (cx, cy) = (o.y + o.h / 2.0, 1.0 - (o.x + o.w / 2.0));
    let (gx, gy) = (outlook.x + outlook.w / 2.0, outlook.y + outlook.h / 2.0);
    assert!((gx - cx).abs() < 0.04 && (gy - cy).abs() < 0.04, "({gx}, {gy}) vs ({cx}, {cy})");

    // The pages look exactly as before.
    {
        let pdfium = pdf2word_core::load_pdfium(None).unwrap();
        let a = pdfium.load_pdf_from_file(&input, None).unwrap();
        let b = pdfium.load_pdf_from_file(&out, None).unwrap();
        for i in 0..2 {
            let ra = pdf2word_core::extract::render_page(&a.pages().get(i).unwrap(), 72.0).unwrap();
            let rb = pdf2word_core::extract::render_page(&b.pages().get(i).unwrap(), 72.0).unwrap();
            assert!(ra.as_bytes() == rb.as_bytes(), "page {} looks different", i + 1);
        }
    }

    // Done twice, nothing more is added.
    let again = tmp("scan-searchable-again.pdf");
    let r2 = make_searchable(&out, None, &again, &opts, None, &mut |_, _| {}).unwrap();
    assert!(r2.pages.is_empty() && r2.with_text == vec![1, 2], "{r2:?}");
    for f in [input, out, again] {
        let _ = std::fs::remove_file(f);
    }
}

/// The lines OCR reads on a page of `pdf`.
fn scan_lines(pdf: &Path, page: usize) -> Vec<String> {
    pdf2word_core::edit::scanned_text(pdf, None, page, "eng", None).unwrap().into_iter().map(|i| i.text).collect()
}

/// Pixels (share) that differ by more than `by` outside `skip` (fractions of the page).
fn changed_outside(a: &Path, b: &Path, skip: [f32; 4], by: u8) -> f64 {
    changed_outside_with(a, b, skip, by, false)
}

/// Like [`changed_outside`], optionally drawing annotations and form fields.
fn changed_outside_with(a: &Path, b: &Path, skip: [f32; 4], by: u8, annotations: bool) -> f64 {
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let da = pdfium.load_pdf_from_file(a, None).unwrap();
    let db = pdfium.load_pdf_from_file(b, None).unwrap();
    let render = |d: &pdfium_render::prelude::PdfDocument| {
        let page = d.pages().get(0).unwrap();
        pdf2word_core::extract::PageTransform::for_text(&page).render_with(&page, 100.0 / 72.0, annotations).unwrap().to_luma8()
    };
    let (ra, rb) = (render(&da), render(&db));
    let (w, h) = (ra.width() as f32, ra.height() as f32);
    let (mut n, mut changed) = (0usize, 0usize);
    for (x, y, p) in ra.enumerate_pixels() {
        let (fx, fy) = (x as f32 / w, y as f32 / h);
        if fx >= skip[0] && fx <= skip[0] + skip[2] && fy >= skip[1] && fy <= skip[1] + skip[3] {
            continue;
        }
        n += 1;
        if p.0[0].abs_diff(rb.get_pixel(x, y).0[0]) > by {
            changed += 1;
        }
    }
    changed as f64 / n.max(1) as f64
}

/// The darkest pixel (luminance) in `rect` (fractions of the page).
fn darkest_in(pdf: &Path, rect: [f32; 4]) -> u8 {
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(pdf, None).unwrap();
    let img = pdf2word_core::extract::render_page(&doc.pages().get(0).unwrap(), 150.0).unwrap().to_luma8();
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (x0, y0) = ((rect[0] * w) as u32, (rect[1] * h) as u32);
    let (x1, y1) = (((rect[0] + rect[2]) * w) as u32, ((rect[1] + rect[3]) * h) as u32);
    (y0..y1.min(img.height())).flat_map(|y| (x0..x1.min(img.width())).map(move |x| (x, y))).map(|(x, y)| img.get_pixel(x, y).0[0]).min().unwrap_or(255)
}

fn scan_edit(input: &Path, out: &Path, find: &str, new_text: &str) -> TextItem {
    let items = pdf2word_core::edit::scanned_text(input, None, 0, "eng", None).unwrap();
    let line = items.iter().find(|i| i.text.contains(find)).unwrap_or_else(|| panic!("{find} not in {:?}", texts(&items))).clone();
    let at = line.scan.clone().expect("scan box");
    let style = NewTextStyle { family: line.font.clone(), bold: line.bold, italic: line.italic, ..Default::default() };
    apply_edits(input, None, &[TextEdit::ScanText { page: 0, at, text: new_text.into(), size: line.size, color: line.color, style, fit: true }], out, None).unwrap();
    line
}

#[test]
fn scanned_lines_are_rewritten_in_the_picture() {
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    let input = fixture("scanned.pdf");
    let items = pdf2word_core::edit::scanned_text(&input, None, 0, "eng", None).unwrap();
    let all = texts(&items);
    assert!(all.iter().any(|t| t == "1. Executive Summary"), "{all:?}");
    // The style of the letters: the heading is large and bold, the body is serif.
    let heading = items.iter().find(|i| i.text == "1. Executive Summary").unwrap();
    assert!(heading.size > 14.0 && heading.bold, "{heading:?}");
    let body = items.iter().find(|i| i.text.starts_with("• Revenue grew")).unwrap_or_else(|| panic!("{all:?}"));
    assert!(body.size > 8.0 && body.size < 13.0, "{body:?}");
    // The fonts are named by the letters' shapes: the page is in Times and
    // Helvetica (as PDFium draws them), whose installed clones are found.
    let families = pdf2word_core::metrics::installed_families();
    if families.iter().any(|f| f == "liberation serif") && families.iter().any(|f| f == "liberation sans") {
        let times = ["Liberation Serif", "FreeSerif", "Tinos", "Nimbus Roman", "Times New Roman"];
        let helvetica = ["Liberation Sans", "FreeSans", "Arimo", "Nimbus Sans", "Arial"];
        let body_fonts: Vec<&str> = items.iter().filter(|i| i.text.starts_with("Layout preservation") || i.text.starts_with("• ")).map(|i| i.font.as_str()).collect();
        assert!(body_fonts.iter().filter(|f| times.contains(f)).count() * 4 >= body_fonts.len() * 3, "{body_fonts:?}");
        assert!(helvetica.contains(&heading.font.as_str()), "{heading:?}");
    }

    // A changed figure: the picture reads the new text, not the old.
    let out = tmp("scan-edited.pdf");
    let line = scan_edit(&input, &out, "Revenue grew", "• Revenue grew by 15% compared to the previous quarter, driven by new contracts.");
    let after = scan_lines(&out, 0);
    assert!(after.iter().any(|t| t.contains("grew by 15% compared")), "{after:?}");
    assert!(!after.iter().any(|t| t.contains("12%")), "{after:?}");
    // The edited line is real text now.
    let visible = text_items(&out, None, 0, None).unwrap();
    assert!(visible.iter().any(|i| !i.invisible && i.text.contains("15%")), "{:?}", texts(&visible));
    // The rest of the page is as scanned (give or take JPEG).
    let skip = [0.0, line.y - 0.01, 1.0, line.h + 0.02];
    let share = changed_outside(&input, &out, skip, 48);
    assert!(share < 0.001, "{share} of the page changed outside the line");

    // A shorter middle: the words after it move up, as scanned, and no
    // trace of the old words is left where they were.
    let closed = tmp("scan-closed.pdf");
    let line = scan_edit(&input, &closed, "Operating costs", "• Operating costs fell thanks to the merger of data centres.");
    let items = pdf2word_core::edit::scanned_text(&closed, None, 0, "eng", None).unwrap();
    let moved = items.iter().find(|i| i.text.contains("data centres")).unwrap_or_else(|| panic!("{:?}", texts(&items)));
    let at = moved.scan.as_ref().unwrap();
    let old = line.scan.as_ref().unwrap();
    let (was, now) = (old.words.iter().find(|w| w.text == "data").unwrap(), at.words.iter().find(|w| w.text == "data").unwrap());
    let pw = old.width / line.w;
    let shift = (at.x - old.x) * pw + now.start - was.start;
    assert!(shift < -50.0, "the words did not move up: {shift} pt\n{at:?}");
    // Nothing is left past the line's new end, up to where it ended.
    let (from, to) = (moved.x + moved.w + 3.0 / pw, line.x + line.w + 3.0 / pw);
    let darkest = darkest_in(&closed, [from, line.y - 0.005, to - from, line.h + 0.01]);
    assert!(darkest > 225, "marks are left where the old words were: {darkest}");

    // A removed line leaves paper.
    let gone = tmp("scan-removed.pdf");
    scan_edit(&input, &gone, "Customer satisfaction", "");
    let after = scan_lines(&gone, 0);
    assert!(!after.iter().any(|t| t.contains("satisfaction")), "{after:?}");
    assert!(after.iter().any(|t| t.contains("Operating costs")), "{after:?}");
    for f in [out, gone, closed] {
        let _ = std::fs::remove_file(f);
    }
}

#[test]
fn scanned_words_keep_their_own_style() {
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    let input = fixture("scanned.pdf");
    let items = pdf2word_core::edit::scanned_text(&input, None, 0, "eng", None).unwrap();
    let line = items.iter().find(|i| i.text.starts_with("Text can be")).unwrap_or_else(|| panic!("{:?}", texts(&items)));
    let words = &line.scan.as_ref().unwrap().words;
    let word = |t: &str| words.iter().find(|w| w.text == t).unwrap_or_else(|| panic!("{t} not in {words:?}"));
    assert!(word("bold,").bold && !word("can").bold, "{words:?}");
    assert!(word("italic,").italic && !word("can").italic, "{words:?}");
    let red = word("red,").color.unwrap_or_else(|| panic!("{words:?}"));
    assert!(red[0] > 150 && red[1] < 100, "{red:?}");
    // Words written in their place take their style.
    let out = tmp("scan-word-styles.pdf");
    scan_edit(&input, &out, "Text can be", &line.text.replace("bold,", "heavy,").replace("italic,", "slanted,").replace("red,", "green,"));
    let after = pdf2word_core::edit::scanned_text(&out, None, 0, "eng", None).unwrap();
    let edited = after.iter().find(|i| i.text.starts_with("Text can be")).unwrap_or_else(|| panic!("{:?}", texts(&after)));
    let words = &edited.scan.as_ref().unwrap().words;
    let word = |t: &str| words.iter().find(|w| w.text == t).unwrap_or_else(|| panic!("{t} not in {words:?}"));
    // Bold as written (OCR's stroke width tells new crisp bold letters from
    // the scan's blurred regular ones only just).
    let written = page_text(&out, None, 0, None).unwrap();
    let drawn = |t: &str| written.items.iter().find(|i| !i.invisible && i.text.trim() == t).unwrap_or_else(|| panic!("{t} not in {:?}", texts(&written.items)));
    assert!(drawn("heavy,").bold && !drawn("heavy,").italic, "{:?}", texts(&written.items));
    assert!(drawn("slanted,").italic && !drawn("slanted,").bold, "{:?}", texts(&written.items));
    // The longer words pushed the rest of the line on as scanned pixels
    // (the formula further along is not retyped).
    assert!(!written.items.iter().any(|i| !i.invisible && i.text.contains("underlined")), "{:?}", texts(&written.items));
    assert!(word("slanted,").italic, "{words:?}");
    assert!(word("green,").color.is_some_and(|c| c[0] > 150 && c[1] < 100), "{words:?}");
    assert!(!word("can").bold && !word("can").italic, "{words:?}");
    let _ = std::fs::remove_file(out);
}

#[test]
fn signatures_are_not_text_on_scans() {
    use pdf2word_core::edit::{make_searchable, SearchableOptions};
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    // The lines to edit are the letter's, not the pen strokes'.
    let input = fixture("signed.pdf");
    let lines = scan_lines(&input, 0);
    assert!(lines.iter().any(|l| l == "Bristol BS1 4QA"), "{lines:?}");
    assert!(lines.iter().all(|l| !l.contains("avav") && !l.contains("vay")), "{lines:?}");
    // Nor does the searchable layer hold them.
    let out = tmp("signed-searchable.pdf");
    let opts = SearchableOptions { language: "eng".into(), ..Default::default() };
    make_searchable(&input, None, &out, &opts, None, &mut |_, _| {}).unwrap();
    let all = texts(&text_items(&out, None, 0, None).unwrap()).join(" ");
    assert!(all.contains("4QA") && all.contains("James Whitfield"), "{all}");
    assert!(!all.contains("avav") && !all.contains("vay"), "{all}");
    let _ = std::fs::remove_file(out);
}

#[test]
fn scanned_fonts_are_named_by_their_shapes() {
    use pdf2word_core::scan;
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    // Lines in known installed fonts, written on a blank page and scanned.
    let fonts = ["Liberation Serif", "DejaVu Sans", "Liberation Sans", "DejaVu Serif", "Liberation Mono"];
    let families = pdf2word_core::metrics::installed_families();
    if !fonts.iter().all(|f| families.contains(&f.to_lowercase())) {
        eprintln!("skipping: the fonts are not installed");
        return;
    }
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let content = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Contents" => content });
    doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let blank = tmp("scan-fonts-blank.pdf");
    doc.save(&blank).unwrap();
    let lines = ["The quick brown fox jumps over the lazy dog.", "Pack my box with five dozen liquor jugs: 1234567890.", "Sphinx of black quartz, judge my vow. HOW VEXINGLY QUICK"];
    let mut edits = Vec::new();
    for (k, f) in fonts.iter().enumerate() {
        for (j, l) in lines.iter().enumerate() {
            let style = NewTextStyle { family: f.to_string(), ..Default::default() };
            edits.push(TextEdit::Insert { page: 0, x: 0.08, y: 0.06 + (k * 4 + j) as f32 * 0.025, text: l.to_string(), size: 11.0, color: [0, 0, 0], style });
        }
    }
    let written = tmp("scan-fonts-written.pdf");
    apply_edits(&blank, None, &edits, &written, None).unwrap();
    let img = {
        let pdfium = pdf2word_core::load_pdfium(None).unwrap();
        let d = pdfium.load_pdf_from_file(&written, None).unwrap();
        let img = pdf2word_core::extract::render_page(&d.pages().get(0).unwrap(), 200.0).unwrap();
        img
    };
    let scanned = tmp("scan-fonts.pdf");
    scan::image_pdf(&[(img, 200.0)], &scanned).unwrap();
    let items = pdf2word_core::edit::scanned_text(&scanned, None, 0, "eng", None).unwrap();
    let named: Vec<&str> = items.iter().map(|i| i.font.as_str()).collect();
    assert_eq!(named.len(), fonts.len() * lines.len(), "{:?}", texts(&items));
    let right = named.iter().enumerate().filter(|(i, f)| **f == fonts[i / lines.len()]).count();
    assert!(right * 10 >= named.len() * 9, "{right} of {} named right: {named:?}", named.len());
    for f in [blank, written, scanned] {
        let _ = std::fs::remove_file(f);
    }
}

#[test]
fn find_and_replace_rewrites_scans() {
    use pdf2word_core::edit::{make_searchable, scan_replace, SearchableOptions};
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    // A searchable scan: the match is in the OCR layer, the replacement in
    // the picture.
    let input = fixture("scanned.pdf");
    let searchable = tmp("scan-find.pdf");
    let opts = SearchableOptions { language: "eng".into(), threads: Some(2), ..Default::default() };
    make_searchable(&input, None, &searchable, &opts, None, &mut |_, _| {}).unwrap();
    let found = find_text(&searchable, None, "12%", FindOptions::default(), None).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let out = tmp("scan-find-replaced.pdf");
    replace_matches_styled(&searchable, None, &found, "15%", &StyleChange::default(), &out, None).unwrap();
    let after = scan_lines(&out, 0);
    assert!(after.iter().any(|t| t.contains("grew by 15% compared")), "{after:?}");
    assert!(!after.iter().any(|t| t.contains("12%")), "{after:?}");
    assert!(find_text(&out, None, "12%", FindOptions::default(), None).unwrap().is_empty());
    assert_eq!(find_text(&out, None, "15%", FindOptions::default(), None).unwrap().len(), 1);

    // A scan without a text layer, replaced twice: once a line is rewritten
    // the page has visible text, and it is still a scan.
    let opts = FindOptions::default();
    let (edits, n, pages) = scan_replace(&input, None, &[("consolidation of two", "merger of")], opts, &[], "eng", None).unwrap();
    assert_eq!((n, pages), (vec![1], vec![0]));
    let once = tmp("scan-replaced-once.pdf");
    apply_edits(&input, None, &edits, &once, None).unwrap();
    assert!(page_text(&once, None, 0, None).unwrap().scanned);
    let (edits, n, _) = scan_replace(&once, None, &[("12%", "15%")], opts, &[], "eng", None).unwrap();
    assert_eq!(n, vec![1]);
    let twice = tmp("scan-replaced-twice.pdf");
    apply_edits(&once, None, &edits, &twice, None).unwrap();
    let after = scan_lines(&twice, 0);
    assert!(after.iter().any(|t| t.contains("merger of data centres")), "{after:?}");
    assert!(after.iter().any(|t| t.contains("grew by 15%")), "{after:?}");
    // A page that is not a scan is left to find_text.
    let (_, n, pages) = scan_replace(&fixture("report.pdf"), None, &[("Revenue", "Income")], opts, &[], "eng", None).unwrap();
    assert_eq!((n, pages.len()), (vec![0], 0));
    // Replacements in one line make one edit of it.
    let (edits, n, _) = scan_replace(&input, None, &[("bold,", "heavy,"), ("red,", "green,"), ("absent", "x")], opts, &[], "eng", None).unwrap();
    assert_eq!((edits.len(), n), (1, vec![1, 1, 0]));
    for f in [searchable, out, once, twice] {
        let _ = std::fs::remove_file(f);
    }
}

#[test]
fn crooked_and_black_and_white_scans_are_edited() {
    use pdf2word_core::scan;
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    let dpi = 150.0;
    let page = {
        let pdfium = pdf2word_core::load_pdfium(None).unwrap();
        let doc = pdfium.load_pdf_from_file(&fixture("report.pdf"), None).unwrap();
        let img = pdf2word_core::extract::render_page(&doc.pages().get(0).unwrap(), dpi).unwrap();
        img
    };
    // Crooked: turned 1.2 degrees.
    let crooked = tmp("scan-crooked.pdf");
    scan::image_pdf(&[(scan::rotate(&page, 1.2), dpi)], &crooked).unwrap();
    let out = tmp("scan-crooked-edited.pdf");
    let line = scan_edit(&crooked, &out, "Operating costs", "Operating costs fell thanks to the consolidation of two data centres.");
    assert!((line.scan.as_ref().unwrap().angle - 1.2).abs() < 0.3, "{line:?}");
    let after = scan_lines(&out, 0);
    assert!(after.iter().any(|t| t.contains("costs fell thanks")), "{after:?}");
    assert!(!after.iter().any(|t| t.contains("decreased")), "{after:?}");

    // Black and white, 1 bit per pixel, as office scanners make them.
    let gray = page.to_luma8();
    let (w, h) = gray.dimensions();
    let row = (w as usize).div_ceil(8);
    let mut bits = vec![0u8; row * h as usize];
    for (x, y, p) in gray.enumerate_pixels() {
        if p.0[0] >= 160 {
            bits[y as usize * row + x as usize / 8] |= 0x80 >> (x % 8);
        }
    }
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut img = Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1 }, bits);
    img.compress().unwrap();
    let img_id = doc.add_object(img);
    let (pw, ph) = (w as f32 * 72.0 / dpi, h as f32 * 72.0 / dpi);
    let content_id = doc.add_object(Stream::new(dictionary! {}, format!("q {pw} 0 0 {ph} 0 0 cm /Im0 Do Q").into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
        "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
        "MediaBox" => vec![0.into(), 0.into(), Object::Real(pw), Object::Real(ph)],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let bw = tmp("scan-bw.pdf");
    doc.save(&bw).unwrap();
    let out_bw = tmp("scan-bw-edited.pdf");
    scan_edit(&bw, &out_bw, "Customer satisfaction", "Customer satisfaction reached a new high.");
    let after = scan_lines(&out_bw, 0);
    assert!(after.iter().any(|t| t.contains("reached a new high")), "{after:?}");
    assert!(!after.iter().any(|t| t.contains("all-time")), "{after:?}");
    // Still a black-and-white picture.
    let saved = Document::load(&out_bw).unwrap();
    let one_bit = saved.objects.values().filter_map(|o| o.as_stream().ok()).filter(|s| s.dict.get(b"Subtype").ok().and_then(|v| v.as_name().ok()) == Some(&b"Image"[..])).all(|s| s.dict.get(b"BitsPerComponent").ok().and_then(|v| v.as_i64().ok()) == Some(1));
    assert!(one_bit);
    for f in [crooked, out, bw, out_bw] {
        let _ = std::fs::remove_file(f);
    }
}

#[test]
fn black_and_white_scans_keep_their_picture() {
    use pdf2word_core::edit::scan_replace;
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    // A 1-bit CCITT scan: PDFium renders it a pixel or two smaller than it
    // is stored, and the edit must not resample the whole page to that.
    let input = fixture("scanned-bw.pdf");
    let (edits, n, _) = scan_replace(&input, None, &[("Quarterly Business", "Yearly Business")], FindOptions::default(), &[], "eng", None).unwrap();
    assert_eq!(n, vec![1]);
    let out = tmp("scan-bw-replaced.pdf");
    apply_edits(&input, None, &edits, &out, None).unwrap();
    let after = scan_lines(&out, 0);
    assert!(after.iter().any(|t| t.contains("Yearly Business Report")), "{after:?}");
    // The page's picture keeps its stored size, and the rest of the page
    // looks as it did.
    let doc = Document::load(&out).unwrap();
    let sizes: Vec<(i64, i64)> = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok() == Some(b"Image".as_slice()))
        .map(|s| (s.dict.get(b"Width").unwrap().as_i64().unwrap(), s.dict.get(b"Height").unwrap().as_i64().unwrap()))
        .collect();
    assert!(sizes.contains(&(1654, 2339)), "{sizes:?}");
    assert!(changed_outside(&input, &out, [0.0, 0.0, 1.0, 0.2], 60) < 0.002);
}

#[test]
fn pdf_ua_check_and_marking() {
    use pdf2word_core::edit::{accessibility, apply_access, auto_tag, check_pdfua, mark_pdfua, AccessChange, Severity};
    if !pdfium_available() {
        return;
    }
    let input = fixture("report.pdf");
    let codes = |r: &pdf2word_core::edit::UaReport| r.issues.iter().filter(|i| i.severity == Severity::Error).map(|i| i.code).collect::<Vec<_>>();
    let before = check_pdfua(&input, None, None).unwrap();
    assert!(!before.passes() && !before.claimed);
    let c = codes(&before);
    for want in ["tagged", "lang", "metadata", "font-embedded", "annot-tagged", "annot-alt"] {
        assert!(c.contains(&want), "{want}: {}", before.report());
    }
    assert!(before.issues.iter().any(|i| i.code == "font-embedded" && i.fixable && i.message.contains("Helvetica")));
    // Untagged: nothing is marked or written.
    let out = tmp("ua.pdf");
    let r = mark_pdfua(&input, None, &out, None).unwrap();
    assert!(!r.passes() && !out.exists());

    // Tagged, with a title and a language: only the pictures need a person.
    let tagged = tmp("ua-tagged.pdf");
    auto_tag(&input, None, Some("en-GB"), &tagged, None).unwrap();
    let titled = tmp("ua-titled.pdf");
    apply_access(&tagged, None, &[AccessChange::Title("Quarterly Business Report".into())], &titled).unwrap();
    let r = mark_pdfua(&titled, None, &out, None).unwrap();
    assert_eq!(codes(&r), vec!["alt", "alt"], "{}", r.report());
    assert!(!r.claimed && !out.exists());
    assert!(r.fixed.iter().any(|f| f.contains("Helvetica (Liberation Sans)")), "{:?}", r.fixed);

    // Described: marked as PDF/UA-1, and the pages look as they did.
    let info = accessibility(&titled, None, None).unwrap();
    let alts: Vec<AccessChange> = info.elements.iter().filter(|e| e.role == "Figure").map(|e| AccessChange::Alt { elem: e.id, text: "A chart".into() }).collect();
    let described = tmp("ua-described.pdf");
    apply_access(&titled, None, &alts, &described).unwrap();
    let r = mark_pdfua(&described, None, &out, None).unwrap();
    assert!(r.passes() && r.claimed, "{}", r.report());
    let after = check_pdfua(&out, None, None).unwrap();
    assert!(after.passes() && after.claimed, "{}", after.report());
    // The embedded fonts have the widths of the ones PDFium drew before:
    // every line keeps its text and place (the pixels differ only in how the
    // letters' edges are smoothed).
    for page in 0..2 {
        let (a, b) = (page_text(&input, None, page, None).unwrap(), page_text(&out, None, page, None).unwrap());
        assert_eq!(a.items.len(), b.items.len());
        for (x, y) in a.items.iter().zip(&b.items) {
            assert_eq!(x.text, y.text);
            assert!((x.x - y.x).abs() < 0.5 && (x.y - y.y).abs() < 0.5 && (x.w - y.w).abs() < 0.5, "{} {:?} {:?}", x.text, (x.x, x.y, x.w), (y.x, y.y, y.w));
        }
    }
    assert!(changed_outside(&input, &out, [0.0, 0.0, 0.0, 0.0], 60) < 0.01);
    let doc = Document::load(&out).unwrap();
    for o in doc.objects.values() {
        let Ok(d) = o.as_dict() else { continue };
        if d.get(b"Type").ok().and_then(|t| t.as_name().ok()) == Some(b"Font".as_slice()) && d.get(b"Subtype").ok().and_then(|t| t.as_name().ok()) == Some(b"Type0".as_slice()) {
            assert!(d.has(b"ToUnicode"));
        }
    }
    // Marking again changes nothing it needs to.
    let again = tmp("ua-again.pdf");
    let r = mark_pdfua(&out, None, &again, None).unwrap();
    assert!(r.passes() && r.fixed.is_empty(), "{:?}", r.fixed);

    // A tag that is not standard needs the role map; standard tags must
    // not be remapped; list items belong in lists.
    let mut doc = Document::load(&out).unwrap();
    let li: Vec<lopdf::ObjectId> = doc.objects.iter().filter(|(_, o)| o.as_dict().ok().and_then(|d| d.get(b"S").ok()).and_then(|s| s.as_name().ok()) == Some(b"LI".as_slice())).map(|(id, _)| *id).collect();
    doc.get_dictionary_mut(li[0]).unwrap().set("S", Object::Name(b"Bullet".to_vec()));
    let custom = tmp("ua-custom.pdf");
    doc.save(&custom).unwrap();
    let r = check_pdfua(&custom, None, None).unwrap();
    assert!(codes(&r).contains(&"structure-type"), "{}", r.report());
    let root = doc.catalog().unwrap().get(b"StructTreeRoot").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(root).unwrap().set("RoleMap", dictionary! { "Bullet" => Object::Name(b"LI".to_vec()) });
    doc.save(&custom).unwrap();
    assert!(check_pdfua(&custom, None, None).unwrap().passes());
    doc.get_dictionary_mut(root).unwrap().set("RoleMap", dictionary! { "Bullet" => Object::Name(b"LI".to_vec()), "P" => Object::Name(b"Span".to_vec()) });
    let l = doc.get_dictionary(li[0]).unwrap().get(b"P").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(l).unwrap().set("S", Object::Name(b"Div".to_vec()));
    doc.save(&custom).unwrap();
    let c = codes(&check_pdfua(&custom, None, None).unwrap());
    assert!(c.contains(&"remapped") && c.contains(&"nesting"), "{c:?}");
    // A title set on a file with no document information at all is kept
    // (the update's trailer points at the new information).
    let mut doc = Document::load(&input).unwrap();
    doc.trailer.remove(b"Info");
    let bare = tmp("ua-no-info.pdf");
    doc.save(&bare).unwrap();
    assert_eq!(accessibility(&bare, None, None).unwrap().title, "");
    let named = tmp("ua-named.pdf");
    apply_access(&bare, None, &[AccessChange::Title("Named".into())], &named).unwrap();
    assert_eq!(accessibility(&named, None, None).unwrap().title, "Named");
    for f in [out, tagged, titled, described, again, custom, bare, named] {
        let _ = std::fs::remove_file(f);
    }
}

/// What poppler's pdfsig says of a file's signatures, when it is installed.
fn pdfsig(path: &Path) -> Option<String> {
    let out = std::process::Command::new("pdfsig").arg(path).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn pdfs_are_signed_and_signatures_checked() {
    use pdf2word_core::edit::{auto_tag, check_pdfua, sign_pdf, verify_signatures, SignOptions};
    let input = fixture("report.pdf");
    assert!(verify_signatures(&input, None).unwrap().is_empty());
    let rsa = SignOptions { certificate: fixture("signer-rsa.p12"), certificate_password: "test".into(), reason: "Approved".into(), location: "London".into(), ..Default::default() };

    // Invisible, with RSA.
    let one = tmp("signed-1.pdf");
    let c = sign_pdf(&input, None, &one, &rsa).unwrap();
    assert!(c.valid() && c.covers_whole, "{}", c.summary());
    assert_eq!((c.field.as_str(), c.signer.as_str(), c.hash.as_str(), c.reason.as_str()), ("Signature1", "Test Signer", "SHA-256", "Approved"));
    let cert = c.certificate.clone().unwrap();
    assert!(cert.self_signed && cert.organization == "pdf2word tests" && cert.issuer.contains("CN=Test Signer"));
    // The original bytes are kept as they were: an incremental update.
    let (orig, signed) = (std::fs::read(&input).unwrap(), std::fs::read(&one).unwrap());
    assert_eq!(&signed[..orig.len()], &orig[..]);
    if let Some(s) = pdfsig(&one) {
        assert!(s.contains("Signature is Valid") && s.contains("Test Signer") && s.contains("Total document signed"), "{s}");
    }

    // A second, visible one with ECDSA: the first stays valid but no longer covers it all.
    let ec = SignOptions { certificate: fixture("signer-ec.p12"), certificate_password: "test".into(), visible: Some((0, [0.55, 0.85, 0.4, 0.08])), ..Default::default() };
    let two = tmp("signed-2.pdf");
    sign_pdf(&one, None, &two, &ec).unwrap();
    let all = verify_signatures(&two, None).unwrap();
    assert_eq!(all.len(), 2);
    assert!(all[0].valid() && !all[0].covers_whole && all[0].later_updates == 1, "{}", all[0].summary());
    assert!(all[1].valid() && all[1].covers_whole && all[1].signer == "Test EC Signer" && all[1].page == Some(0), "{}", all[1].summary());
    if let Some(s) = pdfsig(&two) {
        assert_eq!(s.matches("Signature is Valid").count(), 2, "{s}");
    }
    if pdfium_available() {
        // Drawn in its box and nowhere else.
        assert!(changed_outside_with(&one, &two, [0.55, 0.85, 0.4, 0.08], 60, true) < 0.0005);
        assert!(changed_outside_with(&one, &two, [0.0, 0.0, 0.0, 0.0], 60, true) > 0.001);
    }

    // A field name that is taken, a wrong password.
    assert!(sign_pdf(&one, None, &tmp("x.pdf"), &SignOptions { field: Some("Signature1".into()), ..rsa.clone() }).is_err());
    let err = sign_pdf(&input, None, &tmp("x.pdf"), &SignOptions { certificate_password: "nope".into(), ..rsa.clone() }).unwrap_err();
    assert!(err.to_string().contains("wrong password"), "{err}");

    // Changing a signed byte breaks it.
    let mut bad = signed.clone();
    let at = orig.len() / 2;
    bad[at] = if bad[at] == b'0' { b'1' } else { b'0' };
    let tampered = tmp("signed-bad.pdf");
    std::fs::write(&tampered, &bad).unwrap();
    if let Ok(c) = verify_signatures(&tampered, None) {
        assert!(c.iter().all(|c| !c.valid()), "{:?}", c.iter().map(|c| c.summary()).collect::<Vec<_>>());
    }

    // Edited after signing: still valid for what was signed.
    if pdfium_available() {
        let edited = tmp("signed-edited.pdf");
        let (n, _) = find_replace(&one, None, "Quarterly Business", "Yearly Business", FindOptions::default(), &edited, None).unwrap();
        assert!(n > 0);
        let c = &verify_signatures(&edited, None).unwrap()[0];
        assert!(c.valid() && !c.covers_whole, "{}", c.summary());

        // A tagged document gets the signature tagged too.
        let tagged = tmp("signed-tagged-in.pdf");
        auto_tag(&input, None, Some("en-GB"), &tagged, None).unwrap();
        let out = tmp("signed-tagged.pdf");
        sign_pdf(&tagged, None, &out, &SignOptions { visible: Some((0, [0.1, 0.9, 0.3, 0.06])), ..rsa.clone() }).unwrap();
        let before = check_pdfua(&tagged, None, None).unwrap();
        let after = check_pdfua(&out, None, None).unwrap();
        let annot = |r: &pdf2word_core::edit::UaReport| r.issues.iter().filter(|i| i.code.starts_with("annot") || i.code == "field-name").count();
        assert_eq!(annot(&after), annot(&before), "{}", after.report());
    }
}

#[test]
fn form_fields_are_created_filled_and_signed() {
    use pdf2word_core::edit::{add_form_fields, auto_tag, check_pdfua, sign_pdf, verify_signatures, FieldKind, NewField, SignOptions};
    if !pdfium_available() {
        return;
    }
    let input = fixture("report.pdf");
    let field = |kind, name: &str, rect: [f32; 4], value: &str| NewField { kind, name: name.into(), page: 0, rect, value: value.into(), ..Default::default() };
    let mut fields = vec![
        field(FieldKind::Text, "Name", [0.1, 0.80, 0.35, 0.03], "Ada Lovelace"),
        NewField { multiline: true, tooltip: "Anything we should know".into(), ..field(FieldKind::Text, "Notes", [0.1, 0.84, 0.35, 0.06], "") },
        NewField { read_only: true, ..field(FieldKind::Text, "Ref", [0.5, 0.80, 0.15, 0.03], "R-1") },
        field(FieldKind::CheckBox, "Agree", [0.7, 0.80, 0.025, 0.018], "on"),
        NewField { export: "S".into(), ..field(FieldKind::Radio, "Size", [0.7, 0.84, 0.025, 0.018], "") },
        NewField { export: "M".into(), ..field(FieldKind::Radio, "Size", [0.75, 0.84, 0.025, 0.018], "on") },
        NewField { options: vec!["UK".into(), "France".into(), "Japan".into()], ..field(FieldKind::ComboBox, "Country", [0.5, 0.84, 0.15, 0.03], "France") },
        NewField { options: vec!["Red".into(), "Green".into(), "Blue".into()], ..field(FieldKind::ListBox, "Colour", [0.5, 0.88, 0.15, 0.06], "Green") },
        field(FieldKind::Signature, "Approver", [0.7, 0.88, 0.25, 0.06], ""),
    ];
    let out = tmp("fields.pdf");
    let names = add_form_fields(&input, None, &fields, &out, None).unwrap();
    assert_eq!(names.len(), 9);
    // An update: the original bytes are kept.
    let (orig, made) = (std::fs::read(&input).unwrap(), std::fs::read(&out).unwrap());
    assert_eq!(&made[..orig.len()], &orig[..]);

    let items = annotation_texts(&out, None, None).unwrap();
    let get = |name: &str| items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("{name}: {items:?}"));
    assert_eq!((get("Name").kind, get("Name").value.as_str()), (AnnotKind::TextField, "Ada Lovelace"));
    assert!(get("Notes").multiline && get("Ref").read_only && get("Ref").value == "R-1");
    assert_eq!((get("Agree").kind, get("Agree").value.as_str()), (AnnotKind::CheckBox, "Yes"));
    let sizes: Vec<_> = items.iter().filter(|i| i.name == "Size").collect();
    assert_eq!(sizes.len(), 2);
    assert!(sizes.iter().all(|s| s.kind == AnnotKind::RadioButton && s.value == "M"));
    assert_eq!(sizes.iter().map(|s| s.on_state.clone().unwrap()).collect::<Vec<_>>(), ["S", "M"]);
    assert_eq!((get("Country").kind, get("Country").value.as_str(), get("Country").options.len()), (AnnotKind::ComboBox, "France", 3));
    assert_eq!((get("Colour").kind, get("Colour").value.as_str()), (AnnotKind::ListBox, "Green"));
    // Drawn in their boxes, the page itself untouched.
    let boxes = [[0.09, 0.79, 0.88, 0.16]];
    assert!(changed_outside_with(&input, &out, boxes[0], 60, true) < 0.0005);
    assert!(darkest_in_with_annots(&out, [0.1, 0.80, 0.35, 0.03]) < 100, "the name is drawn");
    assert!(darkest_in_with_annots(&out, [0.7, 0.80, 0.025, 0.018]) < 100, "the tick is drawn");

    // Filled like any form; the read-only one is not.
    let edit = |name: &str, text: &str| {
        let i = get(name);
        TextEdit::AnnotationText { page: i.page, annot: i.annot, text: text.into() }
    };
    let filled = tmp("fields-filled.pdf");
    apply_edits(&out, None, &[edit("Name", "Grace Hopper"), edit("Size", "S"), edit("Agree", "off")], &filled, None).unwrap();
    let after = annotation_texts(&filled, None, None).unwrap();
    let value = |name: &str| after.iter().find(|i| i.name == name).unwrap().value.clone();
    assert_eq!((value("Name"), value("Size"), value("Agree")), ("Grace Hopper".to_string(), "S".to_string(), "Off".to_string()));
    assert!(apply_edits(&out, None, &[edit("Ref", "R-2")], &tmp("x.pdf"), None).is_err());

    // A name that is taken; another button joins its radio group.
    assert!(add_form_fields(&out, None, &[field(FieldKind::Text, "Name", [0.1, 0.1, 0.2, 0.03], "")], &tmp("x.pdf"), None).is_err());
    let more = tmp("fields-more.pdf");
    add_form_fields(&out, None, &[NewField { export: "L".into(), ..field(FieldKind::Radio, "Size", [0.8, 0.84, 0.025, 0.018], "on") }], &more, None).unwrap();
    let sizes: Vec<_> = annotation_texts(&more, None, None).unwrap().into_iter().filter(|i| i.name == "Size").collect();
    assert!(sizes.len() == 3 && sizes.iter().all(|s| s.value == "L"));

    // The empty signature field is signed in place.
    let signed = tmp("fields-signed.pdf");
    let opts = SignOptions { certificate: fixture("signer-rsa.p12"), certificate_password: "test".into(), field: Some("Approver".into()), ..Default::default() };
    let c = sign_pdf(&out, None, &signed, &opts).unwrap();
    assert!(c.valid() && c.covers_whole && c.field == "Approver" && c.page == Some(0), "{}", c.summary());
    assert_eq!(verify_signatures(&signed, None).unwrap().len(), 1);
    assert!(sign_pdf(&signed, None, &tmp("x.pdf"), &opts).unwrap_err().to_string().contains("already signed"));
    assert!(sign_pdf(&out, None, &tmp("x.pdf"), &SignOptions { field: Some("Name".into()), ..opts.clone() }).is_err());
    if let Some(s) = pdfsig(&signed) {
        assert!(s.contains("Signature is Valid"), "{s}");
    }

    // In a tagged file each field is tagged and described.
    let tagged = tmp("fields-tagged-in.pdf");
    auto_tag(&input, None, Some("en-GB"), &tagged, None).unwrap();
    let tagged_out = tmp("fields-tagged.pdf");
    fields.truncate(4);
    add_form_fields(&tagged, None, &fields, &tagged_out, None).unwrap();
    let count = |p: &Path| check_pdfua(p, None, None).unwrap().issues.iter().filter(|i| i.code.starts_with("annot") || i.code == "field-name").count();
    assert_eq!(count(&tagged_out), count(&tagged));
}

/// The darkest pixel in `rect`, annotations and fields drawn.
fn darkest_in_with_annots(pdf: &Path, rect: [f32; 4]) -> u8 {
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(pdf, None).unwrap();
    let page = doc.pages().get(0).unwrap();
    let img = pdf2word_core::extract::PageTransform::for_text(&page).render_with(&page, 150.0 / 72.0, true).unwrap().to_luma8();
    let (w, h) = (img.width() as f32, img.height() as f32);
    let mut min = 255;
    for y in (rect[1] * h) as u32..((rect[1] + rect[3]) * h) as u32 {
        for x in (rect[0] * w) as u32..((rect[0] + rect[2]) * w) as u32 {
            min = min.min(img.get_pixel(x.min(img.width() - 1), y.min(img.height() - 1)).0[0]);
        }
    }
    min
}

/// A page with an oversized photo (shown 2 in wide), the same photo again
/// as a separate object, a two-colour drawing and a picture used only in an
/// annotation's appearance; the content stream is not compressed.
fn heavy_pdf(name: &str) -> PathBuf {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let (pw, ph) = (1600u32, 1600u32);
    let photo: Vec<u8> = (0..pw * ph)
        .flat_map(|i| {
            let (x, y) = (i % pw, i / pw);
            let n = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) % 23;
            [((x * 255 / pw) as u8).saturating_add(n as u8), ((y * 255 / ph) as u8).saturating_add(n as u8), (((x + y) * 127 / pw) as u8).saturating_add(n as u8)]
        })
        .collect();
    let img = |w: u32, h: u32, data: Vec<u8>| {
        let mut s = Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 }, data);
        s.compress().unwrap();
        s
    };
    let photo_id = doc.add_object(img(pw, ph, photo.clone()));
    let twin_id = doc.add_object(img(pw, ph, photo));
    let drawing: Vec<u8> = (0..1600 * 400u32).flat_map(|i| if (i % 1600) < 800 { [255, 255, 255] } else { [30, 60, 200] }).collect();
    let drawing_id = doc.add_object(img(1600, 400, drawing));
    let stamp: Vec<u8> = (0..1000 * 1000u32).flat_map(|i| [(i % 251) as u8, (i % 241) as u8, (i % 239) as u8]).collect();
    let stamp_id = doc.add_object(img(1000, 1000, stamp));
    let ap = doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 50.into(), 50.into()], "Resources" => dictionary! { "XObject" => dictionary! { "S" => stamp_id } } },
        b"q 50 0 0 50 0 0 cm /S Do Q".to_vec(),
    ));
    let annot = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Stamp", "Rect" => vec![400.into(), 700.into(), 450.into(), 750.into()], "AP" => dictionary! { "N" => ap } });
    let content = "q 144 0 0 144 72 600 cm /P Do Q q 72 0 0 72 300 600 cm /T Do Q q 288 0 0 72 72 400 cm /D Do Q BT /F1 12 Tf 72 300 Td (Shrink me) Tj ET ".to_string();
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let font_id = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id, "Annots" => vec![annot.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id }, "XObject" => dictionary! { "P" => photo_id, "T" => twin_id, "D" => drawing_id } },
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    // Left over from an earlier version: used by nothing.
    doc.add_object(Stream::new(dictionary! {}, vec![b'x'; 5000]));
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let path = tmp(name);
    doc.save(&path).unwrap();
    path
}

#[test]
fn pdfs_are_shrunk_and_look_the_same() {
    use pdf2word_core::edit::{shrink_pdf, ShrinkOptions};
    if !pdfium_available() {
        return;
    }
    let input = heavy_pdf("heavy.pdf");
    let pictures = |p: &Path| -> Vec<(i64, i64, String)> {
        let doc = Document::load(p).unwrap();
        let mut v: Vec<_> = doc
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Image"))
            .map(|s| (s.dict.get(b"Width").unwrap().as_i64().unwrap(), s.dict.get(b"Height").unwrap().as_i64().unwrap(), String::from_utf8_lossy(s.dict.get(b"Filter").unwrap().as_name().unwrap()).into_owned()))
            .collect();
        v.sort();
        v
    };

    // Lossless: pictures as they were, the duplicate and the leftover gone.
    let out = tmp("heavy-lossless.pdf");
    let r = shrink_pdf(&input, None, &out, &ShrinkOptions::LOSSLESS, None).unwrap();
    assert!(r.after < r.before && r.duplicates_merged >= 1 && r.objects_removed >= 1 && r.images_scaled == 0, "{}", r.summary());
    assert_eq!(pictures(&out), vec![(1000, 1000, "FlateDecode".into()), (1600, 400, "FlateDecode".into()), (1600, 1600, "FlateDecode".into())]);
    assert_eq!(page_text(&out, None, 0, None).unwrap().items.iter().map(|i| i.text.clone()).collect::<Vec<_>>(), ["Shrink me"]);
    assert!(changed_outside_with(&input, &out, [0.0; 4], 2, true) == 0.0);

    // Medium: the photo (and its twin, now one) at 150 dpi of its largest
    // use (2 in: 300 px) as JPEG, the drawing scaled but lossless, the
    // annotation's picture (a photo) at its size as JPEG.
    let out = tmp("heavy-medium.pdf");
    let r = shrink_pdf(&input, None, &out, &ShrinkOptions::MEDIUM, None).unwrap();
    assert_eq!((r.images_scaled, r.images_recompressed), (2, 1), "{}", r.summary());
    assert!(r.after * 5 < r.before, "{}", r.summary());
    assert_eq!(pictures(&out), vec![(300, 300, "DCTDecode".into()), (600, 150, "FlateDecode".into()), (1000, 1000, "DCTDecode".into())]);
    assert!(changed_outside_with(&input, &out, [0.0; 4], 40, true) < 0.002);
    assert_eq!(page_text(&out, None, 0, None).unwrap().items[0].text, "Shrink me");

    // Strong: smaller still.
    let strong = tmp("heavy-strong.pdf");
    let s = shrink_pdf(&input, None, &strong, &ShrinkOptions::STRONG, None).unwrap();
    assert!(s.after < r.after && pictures(&strong)[0].0 == 192, "{}", s.summary());

    // A file that cannot get smaller is copied; a signed one is told it breaks.
    let small = tmp("small-again.pdf");
    let r2 = shrink_pdf(&strong, None, &small, &ShrinkOptions::LOSSLESS, None).unwrap();
    assert!(r2.after <= r2.before);
    let signed = shrink_pdf(&fixture("digitally-signed.pdf"), None, &tmp("signed-small.pdf"), &ShrinkOptions::LOSSLESS, None).unwrap();
    assert!(signed.notes.iter().any(|n| n.contains("signature")), "{:?}", signed.notes);
}
