//! End-to-end conversion tests on generated sample PDFs
//! (see `tools/make_test_pdfs.py`). They need the PDFium library; when it
//! cannot be found (set `PDFIUM_DYNAMIC_LIB_PATH`) the tests are skipped.

use std::io::Read;

use std::path::{Path, PathBuf};

use pdf2word_core::{convert, ConvertOptions, LayoutMode, OcrMode};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn pdfium_available() -> bool {
    match pdf2word_core::load_pdfium(None) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("skipping: {e}");
            false
        }
    }
}

struct Docx {
    document: String,
    media: usize,
    /// Other XML parts by name (word/footer1.xml, word/numbering.xml …).
    parts: std::collections::HashMap<String, String>,
}

impl Docx {
    fn part(&self, name: &str) -> &str {
        self.parts.get(name).map(|s| s.as_str()).unwrap_or("")
    }
}

fn run(name: &str, mode: LayoutMode) -> Docx {
    run_with(name, &ConvertOptions { layout_mode: mode, ocr_mode: OcrMode::Never, ..Default::default() })
}

fn run_with(name: &str, opts: &ConvertOptions) -> Docx {
    let mode = opts.layout_mode;
    // Tests run in parallel and may convert the same file the same way: each
    // run writes its own file.
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out = std::env::temp_dir().join(format!("pdf2word-test-{}-{n}-{name}-{mode:?}-{}.docx", std::process::id(), opts.detect_headings));
    convert(&fixture(name), &out, opts, None, &mut |_| {}).expect("conversion failed");
    let file = std::fs::File::open(&out).unwrap();
    let mut zip = zip::ZipArchive::new(file).unwrap();
    let mut document = String::new();
    zip.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
    let media = (0..zip.len()).filter(|&i| zip.by_index(i).unwrap().name().starts_with("word/media/")).count();
    let mut parts = std::collections::HashMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let name = f.name().to_string();
        if name.ends_with(".xml") || name.ends_with(".rels") {
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            parts.insert(name, s);
        }
    }
    let _ = std::fs::remove_file(&out);
    Docx { document, media, parts }
}

/// Concatenated text of the document (runs only).
fn text(doc: &str) -> String {
    let mut out = String::new();
    let mut rest = doc;
    while let Some(i) = rest.find("<w:t xml:space=\"preserve\">") {
        rest = &rest[i + 26..];
        let end = rest.find("</w:t>").unwrap();
        out.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    out
}

/// The text of the maths runs (m:t) in a piece of OMML.
fn math_text(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<m:t xml:space=\"preserve\">") {
        rest = &rest[i + 26..];
        let end = rest.find("</m:t>").unwrap();
        out.push_str(&rest[..end].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"));
        rest = &rest[end..];
    }
    out
}

#[test]
fn report_structure_and_formatting() {
    if !pdfium_available() {
        return;
    }
    let d = run("report.pdf", LayoutMode::Flow);
    let t = text(&d.document);
    assert!(t.contains("Quarterly Business Report"));
    // Heading styles from font sizes.
    assert!(d.document.contains(r#"<w:pStyle w:val="Heading1"/>"#));
    // Ruled table with a merged cell.
    assert!(d.document.contains("<w:tbl>"));
    assert!(d.document.contains(r#"<w:gridSpan w:val="2"/>"#));
    assert!(t.contains("Not reported"));
    // Formatting.
    assert!(d.document.contains("<w:b/>"));
    assert!(d.document.contains("<w:i/>"));
    assert!(d.document.contains(r#"<w:u w:val="single"/>"#));
    assert!(d.document.contains(r#"<w:color w:val="C00000"/>"#) || d.document.contains(r#"<w:color w:val="BF0000"/>"#));
    assert!(d.document.contains("<w:position w:val="), "superscript/subscript shift missing");
    assert!(d.document.contains("<w:hyperlink"));
    // Justified paragraphs and first-line indents.
    assert!(d.document.contains(r#"<w:jc w:val="both"/>"#));
    assert!(d.document.contains(r#"w:firstLine="480""#));
    // List items with hanging indent.
    assert!(d.document.contains("w:hanging="));
    // Logo + rasterised chart.
    assert_eq!(d.media, 2);
    // One section per page.
    assert_eq!(d.document.matches("<w:sectPr>").count(), 2);
    // The repeated footer is a Word footer with a page-number field after a right tab.
    let footer = d.part("word/footer1.xml");
    assert!(footer.contains("Quarterly Report - Confidential"), "footer missing");
    assert!(footer.contains(r#"<w:tab w:val="right""#));
    assert!(footer.contains(r#"<w:fldSimple w:instr=" PAGE ">"#));
    assert!(!t.contains("Confidential"), "footer text left in the body");
    assert!(d.document.contains("<w:footerReference"));
    // Bullets are a real Word list (marker removed from the text).
    assert!(d.document.contains("<w:numPr>"));
    assert!(d.part("word/numbering.xml").contains(r#"<w:numFmt w:val="bullet"/>"#));
    assert!(!t.contains('•'));
    // Paragraph styles: Normal carries the body font, the caption is styled.
    let styles = d.part("word/styles.xml");
    assert!(styles.contains(r#"w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/><w:rPr>"#));
    assert!(d.document.contains(r#"<w:pStyle w:val="Caption"/>"#));
    // Reading order.
    let a = t.find("Executive Summary").unwrap();
    let b = t.find("Financial Results").unwrap();
    let c = t.find("Outlook").unwrap();
    assert!(a < b && b < c);
}

#[test]
fn two_column_reading_order() {
    if !pdfium_available() {
        return;
    }
    let d = run("twocol.pdf", LayoutMode::Flow);
    let t = text(&d.document);
    let positions: Vec<usize> = (1..=14).map(|i| t.find(&format!("Section {i}.")).unwrap_or_else(|| panic!("Section {i} missing"))).collect();
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "columns read out of order");
    // Columns are laid out side by side.
    assert!(d.document.contains("<w:gridCol"));
}

#[test]
fn invoice_alignment_and_table() {
    if !pdfium_available() {
        return;
    }
    let d = run("invoice.pdf", LayoutMode::Flow);
    let t = text(&d.document);
    for s in ["INVOICE", "Invoice #: 2024-0042", "Consulting services", "$2,579.50", "Thank you for your business!"] {
        assert!(t.contains(s), "missing {s}");
    }
    assert!(d.document.contains(r#"<w:jc w:val="right"/>"#));
    assert!(d.document.contains(r#"<w:jc w:val="center"/>"#));
    // Address lines keep their line breaks.
    assert!(d.document.contains("<w:br/>"));
}

#[test]
fn exact_mode_uses_frames() {
    if !pdfium_available() {
        return;
    }
    let d = run("report.pdf", LayoutMode::Exact);
    assert!(d.document.contains("<w:framePr"));
    assert!(d.document.contains("<wp:anchor"));
    assert!(d.document.contains("<w:tblpPr"));
}

#[test]
fn page_selection() {
    if !pdfium_available() {
        return;
    }
    let out = std::env::temp_dir().join(format!("pdf2word-test-{}-pages.docx", std::process::id()));
    let opts = ConvertOptions { pages: Some("2".into()), ocr_mode: OcrMode::Never, ..Default::default() };
    let report = convert(&fixture("report.pdf"), &out, &opts, None, &mut |_| {}).unwrap();
    assert_eq!(report.pages, 1);
    let _ = std::fs::remove_file(&out);
}

/// OCR pipeline on a rendered page (no text layer involved): words, table
/// rulings recovered from pixels, and layout analysis.
#[cfg(feature = "ocr")]
#[test]
fn ocr_pipeline_on_rendered_page() {
    use pdf2word_core::model::{Block, RawPage};
    use pdf2word_core::ocr::{detect_rules, words_to_glyphs, OcrEngine, OcrSettings};

    if !pdfium_available() {
        return;
    }
    let mut engine = match OcrEngine::new(OcrSettings::default()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("skipping: {e}");
            return;
        }
    };
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(&fixture("report.pdf"), None).unwrap();
    let page = doc.pages().get(0).unwrap();
    let dpi = 200.0;
    let img = pdf2word_core::extract::render_page(&page, dpi).unwrap();
    let words = engine.recognize(&img, dpi).unwrap();
    let mut raw = RawPage { width: page.width().value, height: page.height().value, ..Default::default() };
    words_to_glyphs(&mut raw, &words, &img, engine.settings());
    raw.rules = detect_rules(&img, dpi, &words);
    assert!(raw.rules.len() >= 8, "table rulings not detected: {}", raw.rules.len());

    let layout = pdf2word_core::layout::analyse_page(&raw, &Default::default());
    let mut all = String::new();
    let mut tables = 0;
    for b in &layout.blocks {
        match b {
            Block::Paragraph(p) => all.push_str(&p.plain_text()),
            Block::Table(t) if !t.layout_only => tables += 1,
            _ => {}
        }
        all.push('\n');
    }
    assert!(all.contains("Quarterly Business Report"), "{all}");
    assert!(all.contains("Executive Summary"));
    assert_eq!(tables, 1, "scanned table not reconstructed");
}

fn run_zip(name: &str) -> zip::ZipArchive<std::io::Cursor<Vec<u8>>> {
    let out = std::env::temp_dir().join(format!("pdf2word-test-{}-{name}-zip.docx", std::process::id()));
    let opts = ConvertOptions { ocr_mode: OcrMode::Never, ..Default::default() };
    convert(&fixture(name), &out, &opts, None, &mut |_| {}).expect("conversion failed");
    let bytes = std::fs::read(&out).unwrap();
    let _ = std::fs::remove_file(&out);
    zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap()
}

#[test]
fn width_compensation_for_condensed_and_tracked_text() {
    if !pdfium_available() {
        return;
    }
    let d = run("fonts.pdf", LayoutMode::Flow);
    // Helvetica drawn at 82% width → character scale; letter-spaced Times → spacing.
    assert!(d.document.contains(r#"<w:w w:val="82"/>"#), "no horizontal scaling");
    assert!(d.document.contains("<w:spacing w:val=\""), "no character spacing");
}

#[test]
fn embeds_pdf_fonts() {
    if !pdfium_available() {
        return;
    }
    let mut z = run_zip("embedded.pdf");
    let mut table = String::new();
    z.by_name("word/fontTable.xml").unwrap().read_to_string(&mut table).unwrap();
    assert!(table.contains(r#"<w:font w:name="Fixture Sans">"#), "{table}");
    let key = table.split("w:fontKey=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let mut obf = Vec::new();
    z.by_name("word/fonts/font1.odttf").unwrap().read_to_end(&mut obf).unwrap();
    let font = pdf2word_core::embed::obfuscate(&obf, &key);
    let face = ttf_parser::Face::parse(&font, 0).expect("embedded font must parse");
    assert_eq!(pdf2word_core::metrics::face_families(&face), vec!["Fixture Sans".to_string()]);
    for c in "Layout preservation".chars().filter(|c| !c.is_whitespace()) {
        assert!(face.glyph_index(c).is_some(), "missing glyph for {c:?}");
    }
    let mut settings = String::new();
    z.by_name("word/settings.xml").unwrap().read_to_string(&mut settings).unwrap();
    assert!(settings.contains("<w:embedTrueTypeFonts/>"));
}

/// The fonts embedded in a converted file: (family, style slot, font data).
fn embedded_fonts(z: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>) -> Vec<(String, String, Vec<u8>)> {
    let mut table = String::new();
    z.by_name("word/fontTable.xml").unwrap().read_to_string(&mut table).unwrap();
    let mut rels = String::new();
    z.by_name("word/_rels/fontTable.xml.rels").unwrap().read_to_string(&mut rels).unwrap();
    let attr = |s: &str, a: &str| s.split(&format!("{a}=\"")).nth(1).and_then(|r| r.split('"').next()).map(str::to_string);
    let mut out = Vec::new();
    for f in table.split("<w:font ").skip(1) {
        let family = attr(f, "w:name").unwrap();
        for e in f.split("<w:embed").skip(1) {
            let slot: String = e.chars().take_while(|c| c.is_alphabetic()).collect();
            let (id, key) = (attr(e, "r:id").unwrap(), attr(e, "w:fontKey").unwrap());
            let rel = rels.split("<Relationship ").find(|r| attr(r, "Id").as_deref() == Some(id.as_str())).unwrap();
            let mut obf = Vec::new();
            z.by_name(&format!("word/{}", attr(rel, "Target").unwrap())).unwrap().read_to_end(&mut obf).unwrap();
            out.push((family.clone(), slot, pdf2word_core::embed::obfuscate(&obf, &key)));
        }
    }
    out
}

/// Checks that the glyphs of `text` in the embedded `font` have the shapes of
/// the PDF's: each glyph's height and width (ink, scaled to the size it is
/// drawn at) against the tight box PDFium measures for that character in the
/// PDF font whose name contains `pdf_font`.
fn same_shapes(pdf: &Path, pdf_font: &str, font: &[u8], text: &str) {
    let face = ttf_parser::Face::parse(font, 0).expect("embedded font must parse");
    let upem = face.units_per_em() as f32;
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(pdf, None).unwrap();
    let mut checked = 0;
    for page in doc.pages().iter() {
        let t = page.text().unwrap();
        for ch in t.chars().iter() {
            let Some(c) = ch.unicode_char() else { continue };
            if c.is_whitespace() || !text.contains(c) || !ch.font_name().contains(pdf_font) {
                continue;
            }
            let Ok(r) = ch.tight_bounds() else { continue };
            let size = ch.scaled_font_size().value;
            let g = face.glyph_index(c).unwrap_or_else(|| panic!("{c:?} is missing from the embedded {pdf_font}"));
            let b = face.glyph_bounding_box(g).unwrap();
            let (w, h) = ((b.x_max - b.x_min) as f32 * size / upem, (b.y_max - b.y_min) as f32 * size / upem);
            let (pw, ph) = (r.width().value, r.height().value);
            assert!((w - pw).abs() < 0.04 * size && (h - ph).abs() < 0.04 * size, "{pdf_font} {c:?}: {w:.2} x {h:.2} pt rebuilt, {pw:.2} x {ph:.2} pt in the PDF");
            checked += 1;
        }
    }
    assert!(checked >= text.chars().filter(|c| !c.is_whitespace()).count(), "only {checked} characters of {text:?} checked in {pdf_font}");
}

#[test]
fn embeds_type1_fonts_rebuilt_as_truetype() {
    if !pdfium_available() {
        return;
    }
    // LaTeX: Computer Modern (Type 1) takes its own name instead of Cambria.
    let mut z = run_zip("math.pdf");
    let fonts = embedded_fonts(&mut z);
    let names: Vec<&str> = fonts.iter().map(|f| f.0.as_str()).collect();
    assert!(names.contains(&"CMR10") && names.contains(&"CMBX12"), "{names:?}");
    let mut document = String::new();
    z.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
    assert!(document.contains(r#"w:ascii="CMR10""#));
    let cmr = &fonts.iter().find(|f| f.0 == "CMR10").unwrap();
    assert_eq!(cmr.1, "Regular");
    let face = ttf_parser::Face::parse(&cmr.2, 0).unwrap();
    assert_eq!(pdf2word_core::metrics::face_families(&face), vec!["CMR10".to_string()]);
    // Advances are the PDF's widths (CMR10's x is 0.528 em).
    let x = face.glyph_index('x').unwrap();
    assert_eq!(face.glyph_hor_advance(x), Some(528));
    // TeX fonts have no space: the rebuilt one has an empty one, a third of an em wide.
    let space = face.glyph_index(' ').expect("a space");
    assert!(face.glyph_bounding_box(space).is_none() && face.glyph_hor_advance(space) == Some(333));
    same_shapes(&fixture("math.pdf"), "CMR10", &cmr.2, "Normal text continues");
    let bx = &fonts.iter().find(|f| f.0 == "CMBX12").unwrap();
    assert_eq!(bx.1, "Bold");
    same_shapes(&fixture("math.pdf"), "CMBX12", &bx.2, "Equations");
    // Without embedding the stand-in stays.
    let out = std::env::temp_dir().join(format!("pdf2word-test-{}-math-noembed.docx", std::process::id()));
    let opts = ConvertOptions { ocr_mode: OcrMode::Never, embed_fonts: false, ..Default::default() };
    convert(&fixture("math.pdf"), &out, &opts, None, &mut |_| {}).unwrap();
    let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
    let mut document = String::new();
    z.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
    let _ = std::fs::remove_file(&out);
    assert!(!document.contains("CMR10") && document.contains("Cambria"));
}

#[test]
fn embeds_cff_fonts_rebuilt_as_truetype() {
    if !pdfium_available() {
        return;
    }
    // CID-keyed CFF, inside an OpenType font and bare (cff.pdf: Inter).
    let mut z = run_zip("cff.pdf");
    let fonts = embedded_fonts(&mut z);
    let regular = fonts.iter().find(|f| f.0 == "Inter" && f.1 == "Regular").unwrap_or_else(|| panic!("{:?}", fonts.iter().map(|f| (&f.0, &f.1)).collect::<Vec<_>>()));
    let bold = fonts.iter().find(|f| f.0 == "Inter" && f.1 == "Bold").expect("bold Inter");
    same_shapes(&fixture("cff.pdf"), "Inter-Regular", &regular.2, "Rebuilt outlines: quick brown fox, 0123456789.");
    same_shapes(&fixture("cff.pdf"), "Inter-Bold", &bold.2, "Bold CFF text keeps its own shapes.");
}

#[test]
fn right_to_left_text() {
    if !pdfium_available() {
        return;
    }
    for name in ["rtl.pdf", "rtl-office.pdf"] {
        let d = run(name, LayoutMode::Flow);
        let t = text(&d.document);
        assert!(d.document.contains("<w:bidi/>"), "{name}: no bidi paragraphs");
        assert!(d.document.contains("<w:rtl/>"), "{name}: no rtl runs");
        // Logical (reading) order, not the visual order stored in the PDF.
        assert!(t.contains("מסמך לדוגמה בעברית"), "{name}: {t}");
        assert!(t.contains("English"), "{name}: Latin run lost");
        assert!(t.contains("2024"), "{name}: number reversed");
    }
}

/// A CJK font is available to PDFium (system font directories).
fn fonts_with_cjk() -> bool {
    let dirs = ["/usr/share/fonts", "/usr/local/share/fonts", "/System/Library/Fonts", "/Library/Fonts", "C:\\Windows\\Fonts"];
    fn walk(p: &Path, depth: usize) -> bool {
        let Ok(rd) = std::fs::read_dir(p) else { return false };
        rd.flatten().any(|e| {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_lowercase();
            if path.is_dir() {
                depth < 4 && walk(&path, depth + 1)
            } else {
                ["cjk", "msgothic", "msmincho", "yugoth", "hiragino", "ipag", "ipam", "takao", "wqy", "droidsansfallback", "notosansjp", "notoserifjp"].iter().any(|k| name.contains(k))
            }
        })
    }
    dirs.iter().any(|d| walk(Path::new(d), 0))
}

#[test]
fn rotated_and_vertical_text_boxes() {
    if !pdfium_available() {
        return;
    }
    let d = run("rotated.pdf", LayoutMode::Flow);
    let t = text(&d.document);
    // The Japanese column uses a non-embedded CID font: PDFium can only place
    // its glyphs when a CJK font is installed (e.g. fonts-noto-cjk).
    let cjk = !t.is_empty() && fonts_with_cjk();
    if !cjk {
        eprintln!("no CJK font installed: the vertical Japanese column is not checked");
    }
    assert_eq!(d.document.matches("<wps:wsp>").count(), if cjk { 3 } else { 2 }, "expected sidebar, watermark (and vertical column)");
    assert!(d.document.contains(r#"vert="vert270""#), "90° sidebar should use vert270");
    if cjk {
        assert!(d.document.contains(r#"vert="eaVert""#), "Japanese column should be eaVert");
        assert!(t.contains("縦書きの日本語"), "missing the Japanese column");
    }
    assert!(d.document.contains(r#"<a:xfrm rot="19800000">"#), "30° watermark rotation");
    for s in ["Confidential sidebar label", "DRAFT"] {
        assert!(t.contains(s), "missing {s}");
    }
    // The body text stays ordinary horizontal text.
    assert!(t.contains("Body text stays horizontal."));
}

#[test]
fn equations_become_office_math() {
    if !pdfium_available() {
        return;
    }
    let d = run("math.pdf", LayoutMode::Flow);
    let doc = &d.document;
    assert!(doc.matches("<m:oMath>").count() >= 6, "inline and display equations");
    for tag in ["<m:f>", "<m:rad>", "<m:nary>", "<m:sSup>", "<m:sSub>"] {
        assert!(doc.contains(tag), "missing {tag}");
    }
    // Fraction of the quadratic formula: numerator with a radical, denominator 2a.
    assert!(doc.contains(r#"<m:den><m:r><w:rPr><w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math"/>"#));
    // The matrix and the case distinction are Word structures, not pictures,
    // on one line as in the PDF: (1 2; 3 4) and an open brace with its
    // columns flush left.
    assert_eq!(d.media, 0);
    let line = doc.split("<m:oMath>").find(|m| m.contains("<m:m>")).expect("matrix");
    assert_eq!(line.matches("<m:m>").count(), 2, "{line}");
    assert!(line.contains(r#"<m:begChr m:val="("/><m:endChr m:val=")"/>"#));
    assert!(line.contains(r#"<m:begChr m:val="{"/><m:endChr m:val=""/>"#));
    assert_eq!(line.matches("<m:mr>").count(), 4);
    assert!(line.contains(r#"<m:mcJc m:val="left"/>"#));
    let cells: Vec<String> = line.split("<m:e>").skip(1).map(math_text).collect();
    for c in ["1", "2", "3", "4", "x≥0", "−x", "x<0"] {
        assert!(cells.iter().any(|t| t.starts_with(c)), "cell {c} in {cells:?}");
    }
    // Surrounding text is untouched.
    assert!(text(doc).contains("Normal text continues after the equations."));
}

#[test]
fn aligned_lines_become_one_equation() {
    if !pdfium_available() {
        return;
    }
    // math.pdf with an align block added below.
    let d = run("aligned.pdf", LayoutMode::Flow);
    let doc = &d.document;
    // Three lines with their relations one under the other: one equation,
    // a two-column array with the left sides flush right.
    let block: Vec<&str> = doc.split("<m:oMath>").filter(|m| m.contains(r#"<m:mcJc m:val="right"/>"#)).collect();
    assert_eq!(block.len(), 1);
    let block = block[0].split("</m:oMath>").next().unwrap();
    assert_eq!(block.matches("<m:mr>").count(), 3);
    assert!(block.contains(r#"<m:mcJc m:val="right"/></m:mcPr></m:mc><m:mc><m:mcPr><m:count m:val="1"/><m:mcJc m:val="left"/>"#));
    let rows: Vec<String> = block.split("<m:mr>").skip(1).map(math_text).collect();
    assert!(rows[0].starts_with("f(x)=(x+1"), "{rows:?}");
    assert!(rows[1].starts_with("=x2+2x+1"), "{rows:?}");
    assert!(rows[2].starts_with("≥2x+1"), "{rows:?}");
    let t = text(doc);
    assert!(t.contains("Aligned lines:") && t.contains("That is all."));
    // The structure view names what the equations become.
    let boxes = pdf2word_core::page_structure(&fixture("aligned.pdf"), None, 0, None).unwrap();
    let labels: Vec<&str> = boxes.iter().filter(|b| b.kind == "equation").map(|b| b.label.as_str()).collect();
    assert_eq!(labels.len(), 5, "{labels:?}");
    assert!(labels.contains(&"Equation with a matrix and a case distinction"), "{labels:?}");
    assert!(labels.contains(&"Equation, 3 aligned lines"), "{labels:?}");
    // The rest of the page is as in math.pdf: the matrix line is not joined in.
    assert_eq!(doc.matches("<m:oMath>").count(), run("math.pdf", LayoutMode::Flow).document.matches("<m:oMath>").count() + 1);
}

#[cfg(feature = "ocr")]
#[test]
fn ocr_detects_bold_italic_and_font_class() {
    use pdf2word_core::model::{Generic, RawPage};
    use pdf2word_core::ocr::{words_to_glyphs, OcrEngine, OcrSettings};

    if !pdfium_available() {
        return;
    }
    let Ok(mut engine) = OcrEngine::new(OcrSettings::default()) else { return };
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(&fixture("typography.pdf"), None).unwrap();
    let page = doc.pages().get(0).unwrap();
    let img = pdf2word_core::extract::render_page(&page, 200.0).unwrap();
    let words = engine.recognize(&img, 200.0).unwrap();
    let mut raw = RawPage { width: page.width().value, height: page.height().value, ..Default::default() };
    words_to_glyphs(&mut raw, &words, &img, engine.settings());
    // Style of the first glyph of each line, keyed by the line's first word.
    let mut lines: Vec<(f32, String, (Generic, bool, bool))> = Vec::new();
    for g in &raw.glyphs {
        if !lines.iter().any(|(b, _, _)| (b - g.baseline).abs() < 3.0) {
            let st = &raw.styles[g.style];
            let word: String = raw
                .glyphs
                .iter()
                .filter(|o| (o.baseline - g.baseline).abs() < 3.0 && o.bbox.x0 < g.bbox.x0 + 60.0)
                .map(|o| o.ch)
                .collect();
            lines.push((g.baseline, word, (st.generic, st.bold, st.italic)));
        }
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let expected = [
        (Generic::Serif, false, false),
        (Generic::Serif, true, false),
        (Generic::Serif, false, true),
        (Generic::Sans, false, false),
        (Generic::Sans, true, false),
        (Generic::Sans, false, true),
        (Generic::Mono, false, false),
        (Generic::Mono, true, false),
    ];
    assert_eq!(lines.len(), expected.len(), "{lines:?}");
    for ((_, word, got), want) in lines.iter().zip(expected) {
        assert_eq!(*got, want, "line starting {word:?}");
    }
}

#[test]
fn headers_footers_lists_and_footnotes() {
    if !pdfium_available() {
        return;
    }
    let d = run("structure.pdf", LayoutMode::Flow);
    let t = text(&d.document);
    // Header on pages 2-3 only: a distinct, empty first-page header; the footer is on every page.
    assert!(d.part("word/header1.xml").contains("Annual Review 2025"));
    assert!(!d.part("word/header2.xml").contains("Annual Review"));
    assert!(d.part("word/footer2.xml").contains(r#"w:instr=" PAGE ""#), "first-page footer must keep the page number");
    assert!(d.document.contains("<w:titlePg/>"));
    assert_eq!(d.document.matches("<w:titlePg/>").count(), 1, "only the first section has a title page");
    let footer = d.part("word/footer1.xml");
    assert!(footer.contains(r#"w:instr=" PAGE ""#) && footer.contains(r#"w:instr=" NUMPAGES ""#));
    assert!(!t.contains("Annual Review") && !t.contains("of 3"), "header/footer text left in the body");
    // Nested numbered list: decimal level 0, lower-letter level 1, numbering continues after the nested items.
    let numbering = d.part("word/numbering.xml");
    assert!(numbering.contains(r#"<w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/>"#));
    assert!(numbering.contains(r#"<w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/>"#));
    assert!(d.document.contains(r#"<w:ilvl w:val="1"/>"#));
    assert!(!t.contains("a)") && !t.contains("3. Third"), "typed list markers left in the text");
    // Footnotes: six notes, referenced from the body, removed from the page bottom.
    let notes = d.part("word/footnotes.xml");
    assert!(notes.contains("Source for the first fact on page 1."));
    assert!(notes.contains("Explanation of the second claim on page 3."));
    assert!(d.document.contains(r#"<w:footnoteReference w:id="6"/>"#));
    assert!(!t.contains("Source for the first fact"));
    assert!(d.part("word/settings.xml").contains("<w:footnotePr>"));
}

#[test]
fn booktabs_and_header_rows() {
    if !pdfium_available() {
        return;
    }
    let d = run("tables.pdf", LayoutMode::Flow);
    let t = text(&d.document);
    // The booktabs table (horizontal rules only) is one table with its header row inside.
    let first_table = &d.document[d.document.find("<w:tbl>").unwrap()..d.document.find("</w:tbl>").unwrap()];
    assert!(text(first_table).contains("Accuracy") && text(first_table).contains("0.903"));
    assert_eq!(first_table.matches("<w:tr>").count(), 5);
    assert!(!first_table.contains(r#"<w:left w:val="single""#), "booktabs tables have no vertical borders");
    // Numeric columns are right-aligned.
    assert!(first_table.contains(r#"<w:jc w:val="right"/>"#));
    // The shaded, bold first row of the inventory repeats on every page.
    assert!(d.document.contains("<w:tblHeader/>"));
    assert!(d.document.contains(r#"<w:shd w:val="clear" w:color="auto" w:fill="D9E2F3"/></w:tcPr>"#), "header shading belongs to the cells");
    assert!(t.contains("A-045"));
}

#[test]
fn continuous_mode_joins_pages_and_columns() {
    if !pdfium_available() {
        return;
    }
    // A table broken over two pages becomes one table; the repeated header row is dropped.
    let d = run("tables.pdf", LayoutMode::Continuous);
    assert_eq!(d.document.matches("<w:tbl>").count(), 2);
    assert_eq!(text(&d.document).matches("Description").count(), 1);
    assert!(d.document.contains("<w:tblHeader/>"));
    // No page-per-section structure.
    assert_eq!(d.document.matches("<w:sectPr>").count(), 1);

    // Two text columns become a Word column section; paragraphs split by a column or page break are joined.
    let d = run("twocol.pdf", LayoutMode::Continuous);
    assert!(d.document.contains(r#"<w:cols w:num="2""#));
    assert!(d.document.contains(r#"<w:type w:val="continuous"/>"#));
    let paragraphs: Vec<String> = d.document.split("</w:p>").map(text).collect();
    for i in 1..=14 {
        let start = format!("Section {i}.");
        let p = paragraphs.iter().find(|p| p.contains(&start)).unwrap_or_else(|| panic!("{start} missing"));
        assert!(p.trim_end().ends_with("separate lines."), "{start} was not joined: {p}");
    }
}

#[test]
fn outline_links_toc_comments_forms_and_shapes() {
    if !pdfium_available() {
        return;
    }
    let d = run("annotated.pdf", LayoutMode::Flow);
    let doc = &d.document;
    // Outline entries are headings with bookmarks; "2.1" is one level down.
    assert!(doc.contains(r#"<w:pStyle w:val="Heading2"/>"#));
    assert_eq!(doc.matches(r#"<w:bookmarkStart w:id="#).count(), 4);
    // The table of contents: TOC field, dot leaders, entries linked to the headings.
    assert!(doc.contains(r#"<w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; \h \z \u </w:instrText>"#));
    assert_eq!(doc.matches(r#"w:leader="dot""#).count(), 4);
    assert_eq!(doc.matches(r#"<w:hyperlink w:anchor="_Toc"#).count(), 4);
    assert!(doc.contains(r#"<w:pStyle w:val="TOC2"/>"#));
    // Review: comments with authors, the highlight as shading.
    let comments = d.part("word/comments.xml");
    assert!(comments.contains(r#"w:author="Reviewer""#) && comments.contains("Is this supported by the data?"));
    assert!(comments.contains("Please add the instrument model.") && comments.contains("Check the week 3 value."));
    assert_eq!(doc.matches("<w:commentReference").count(), 3);
    assert!(doc.contains(r#"w:fill="FFFF00""#));
    // Form fields are content controls with their values.
    assert!(doc.contains(r#"<w:alias w:val="name"/>"#) && text(doc).contains("Ada Lovelace"));
    assert!(doc.contains(r#"<w14:checked w14:val="1"/>"#));
    assert!(doc.contains(r#"<w:listItem w:displayText="Sweden" w:value="Sweden"/>"#));
    // The bar chart is a group of editable shapes (with the picture as fallback);
    // the reviewer's rectangle is a picture over the page.
    assert!(doc.contains("<wpg:wgp>") && doc.contains("<mc:Fallback>"));
    assert!(doc.matches("<a:custGeom>").count() >= 6);
    assert!(doc.contains("Week 3"));
    assert!(doc.contains(r#"relativeHeight="2517"#));
}

/// The text of the runs whose properties contain `mark`.
fn marked_text(doc: &str, mark: &str) -> String {
    doc.split("<w:r>")
        .filter(|r| r.split("</w:rPr>").next().is_some_and(|p| p.contains(mark)))
        .map(text)
        .collect()
}

#[test]
fn review_marks_keep_colours_and_free_text_becomes_a_text_box() {
    if !pdfium_available() {
        return;
    }
    for mode in [LayoutMode::Flow, LayoutMode::Exact] {
        let d = run("markup.pdf", mode);
        let doc = &d.document;
        // Each mark in its own colour, on its words only (not the space after them).
        assert_eq!(marked_text(doc, r#"w:fill="8CE673""#), "twelve percent", "{mode:?}");
        assert_eq!(marked_text(doc, r#"<w:u w:val="single" w:color="D91A1A"/>"#), "flat", "{mode:?}");
        assert_eq!(marked_text(doc, r#"<w:u w:val="wave" w:color="1A4DD9"/>"#), "stable exchange rates", "{mode:?}");
        assert_eq!(marked_text(doc, "<w:strike/>"), "pause", "{mode:?}");
        // The highlight's note is a comment.
        let comments = d.part("word/comments.xml");
        assert!(comments.contains(r#"w:author="Reviewer""#) && comments.contains("Which markets?"), "{mode:?}");
        assert_eq!(doc.matches("<w:commentReference").count(), 1, "{mode:?}");
        // The free-text note is an editable text box with its fill, border and wrapping, not a picture.
        assert_eq!(d.media, 0, "{mode:?}");
        assert!(text(doc).contains("Check these figures with the finance team."), "{mode:?}");
        assert!(doc.contains(r#"<a:solidFill><a:srgbClr val="FFF7CC"/></a:solidFill>"#), "{mode:?}");
        assert!(doc.contains(r#"<a:ln w="12700"><a:solidFill><a:srgbClr val="1F3A93"/></a:solidFill></a:ln>"#), "{mode:?}");
        assert!(doc.contains(r#"wrap="square""#), "{mode:?}");
    }
    let boxes = pdf2word_core::page_structure(&fixture("markup.pdf"), None, 0, None).unwrap();
    assert!(boxes.iter().any(|b| b.kind == "textbox" && b.label == "Text box (a free-text annotation)"));
    assert!(boxes.iter().any(|b| b.kind == "comment"));
}

/// Header parts referenced by the section of the given page (0-based), with
/// their type (default, even, first).
fn page_headers(d: &Docx, page: usize) -> Vec<(String, String)> {
    let sect = d.document.split("<w:sectPr>").nth(page + 1).unwrap_or("");
    let rels = d.part("word/_rels/document.xml.rels");
    sect.split("<w:headerReference ")
        .skip(1)
        .filter_map(|r| {
            let ty = r.split("w:type=\"").nth(1)?.split('"').next()?;
            let id = r.split("r:id=\"").nth(1)?.split('"').next()?;
            let target = rels.split(&format!("Id=\"{id}\"")).nth(1)?.split("Target=\"").nth(1)?.split('"').next()?;
            Some((ty.to_string(), d.part(&format!("word/{target}")).to_string()))
        })
        .collect()
}

#[test]
fn running_heads_follow_the_chapters() {
    if !pdfium_available() {
        return;
    }
    // Chapter titles in capitals on even pages, the section on odd pages: one
    // odd and one even header, each with a field that follows the headings.
    for mode in [LayoutMode::Flow, LayoutMode::Continuous] {
        let d = run("book.pdf", mode);
        let headers: Vec<&String> = d.parts.iter().filter(|(k, _)| k.starts_with("word/header")).map(|(_, v)| v).collect();
        let field = |instr: &str| headers.iter().filter(|h| h.contains(instr)).count();
        assert_eq!(field(r#"w:instr=" STYLEREF &quot;heading 1&quot; \* Upper ""#), 1, "{mode:?}");
        assert_eq!(field(r#"w:instr=" STYLEREF &quot;heading 2&quot; ""#), 1, "{mode:?}");
        assert_eq!(field("<w:caps/>"), 1, "{mode:?}");
        assert_eq!(field(r#"w:instr=" PAGE ""#), 2, "{mode:?}");
        assert!(d.part("word/settings.xml").contains("<w:evenAndOddHeaders/>"), "{mode:?}");
        // The running titles left the body; the headings are there once each.
        let body = text(&d.document);
        assert!(!body.contains("EARLY MEASUREMENTS") && !body.contains("LATER SURVEYS"), "{mode:?}");
        assert_eq!(body.matches("Calibration").count(), 1, "{mode:?}");
        assert_eq!(body.matches("Inland Sites").count(), 1, "{mode:?}");
        assert!(d.document.contains(r#"<w:pStyle w:val="Heading1"/>"#) && d.document.contains(r#"<w:pStyle w:val="Heading2"/>"#));
    }
    // Chapter openings (pages 1 and 5) have no header in the page-by-page layout
    // (the first page through its own first-page header).
    let d = run("book.pdf", LayoutMode::Flow);
    let blank = |(ty, h): &(String, String), first: bool| (ty == "first") != first || !h.contains("<w:t");
    assert!(page_headers(&d, 0).iter().any(|h| h.0 == "first") && page_headers(&d, 0).iter().all(|h| blank(h, true)));
    assert!(page_headers(&d, 4).iter().all(|h| blank(h, false)));
    assert!(page_headers(&d, 1).iter().any(|h| h.1.contains("STYLEREF &quot;heading 1&quot;")));

    // Without headings to follow, each page keeps its own title.
    let opts = ConvertOptions { layout_mode: LayoutMode::Flow, ocr_mode: OcrMode::Never, detect_headings: false, navigation: false, ..Default::default() };
    let d = run_with("book.pdf", &opts);
    assert!(!d.parts.values().any(|p| p.contains("STYLEREF")));
    for (page, title) in [(1, "EARLY MEASUREMENTS"), (2, "Calibration"), (3, "EARLY MEASUREMENTS"), (5, "LATER SURVEYS"), (6, "Inland Sites")] {
        let headers = page_headers(&d, page);
        assert!(!headers.is_empty() && headers.iter().all(|(_, h)| text(h).contains(title) && h.contains(" PAGE ")), "page {}: {headers:?}", page + 1);
    }
    let body = text(&d.document);
    assert!(!body.contains("EARLY MEASUREMENTS") && !body.contains("LATER SURVEYS"));
}

#[test]
fn right_to_left_lists_become_word_lists() {
    if !pdfium_available() {
        return;
    }
    let d = run("rtl-lists.pdf", LayoutMode::Flow);
    let doc = &d.document;
    // Hebrew numbers with a nested Hebrew-letter level, Arabic bullets and Arabic letters.
    let numbering = d.part("word/numbering.xml");
    for fmt in ["decimal", "hebrew1", "bullet", "arabicAlpha"] {
        assert!(numbering.contains(&format!(r#"<w:numFmt w:val="{fmt}"/>"#)), "{fmt}");
    }
    assert_eq!(doc.matches("<w:numPr>").count(), 11);
    assert_eq!(doc.matches(r#"<w:ilvl w:val="1"/>"#).count(), 2);
    // The typed markers are gone (Word draws them), the items are right-to-left
    // paragraphs with a hanging indent from the start (right) edge.
    let paras: Vec<&str> = doc.split("<w:p>").filter(|p| p.contains("<w:numPr>")).collect();
    assert!(paras.iter().all(|p| p.contains("<w:bidi/>") && p.contains("w:hanging=") && !p.contains("<w:tab/>")));
    let body = text(doc);
    for marker in ["1.", "2.", "א.", "ב.", "أ.", "ت.", "•"] {
        assert!(!body.contains(marker), "{marker} left in the text");
    }
    // Lam-alef ligatures keep their reading order.
    assert!(body.contains("ملاحظات") && body.contains("الارتفاع"), "{body}");
}

#[test]
fn ocr_straightens_turned_and_skewed_scans() {
    use pdf2word_core::model::RawPage;
    use pdf2word_core::ocr::{process_scan, OcrEngine, OcrSettings};
    use pdf2word_core::scan;

    if !pdfium_available() {
        return;
    }
    let Ok(mut engine) = OcrEngine::new(OcrSettings::default()) else { return };
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(&fixture("report.pdf"), None).unwrap();
    let page = doc.pages().get(0).unwrap();
    let dpi = 150.0;
    let upright = pdf2word_core::extract::render_page(&page, dpi).unwrap();
    // Scanned sideways and slightly crooked.
    let scan_img = scan::rotate(&scan::quarter_turn(&upright, 1), 2.0);
    let (w, h) = (page.width().value, page.height().value);
    let mut raw = RawPage { width: h, height: w, ..Default::default() };
    let rep = process_scan(&mut engine, &mut raw, scan_img, dpi, &Default::default(), true).unwrap();
    assert_eq!(rep.quarter_turns, 3, "{rep:?}");
    assert!((rep.deskew + 2.0).abs() < 0.5, "{rep:?}");
    assert_eq!((raw.width, raw.height), (w, h), "page not turned upright");
    let text: String = raw.glyphs.iter().map(|g| g.ch).collect();
    assert!(text.contains("ExecutiveSummary") || text.contains("Executive"), "{text}");
}

#[test]
fn signatures_stamps_and_handwriting_stay_pictures() {
    use pdf2word_core::model::RawPage;
    use pdf2word_core::ocr::{process_scan, OcrEngine, OcrSettings};

    if !pdfium_available() {
        return;
    }
    let Ok(mut engine) = OcrEngine::new(OcrSettings::default()) else { return };
    let pdfium = pdf2word_core::load_pdfium(None).unwrap();
    let doc = pdfium.load_pdf_from_file(&fixture("signed.pdf"), None).unwrap();
    let page = doc.pages().get(0).unwrap();
    let img = pdf2word_core::extract::render_page(&page, 300.0).unwrap();
    let mut raw = RawPage { width: page.width().value, height: page.height().value, ..Default::default() };
    let opts = pdf2word_core::extract::ExtractOptions { extract_images: true, ..Default::default() };
    let rep = process_scan(&mut engine, &mut raw, img, 300.0, &opts, true).unwrap();
    // The letter's text, all of it (a line read with a scrawl at its end
    // too), and none of the pen strokes read as letters.
    let text: String = raw.glyphs.iter().map(|g| g.ch).collect();
    for want in ["BristolBS14QA", "Yourssincerely,", "JamesWhitfield,SalesDirector", "cc:Accountsdepartment"] {
        assert!(text.contains(want), "{want} not in {text}");
    }
    assert!(!text.contains("avav") && !text.contains("vay"), "{text}");
    assert!(rep.marks.len() >= 2, "{rep:?}");
    // The signature, the margin note and the stamp are pictures, whole.
    let pictured = |x: f32, y: f32| raw.images.iter().find(|im| im.bbox.contains_point(x, y)).map(|im| im.bbox);
    let signature = pictured(130.0, 340.0).unwrap_or_else(|| panic!("no signature picture: {:?}", raw.images.iter().map(|i| i.bbox).collect::<Vec<_>>()));
    assert!(signature.x0 < 80.0 && signature.x1 > 240.0, "{signature:?}");
    assert!(pictured(450.0, 130.0).is_some(), "no picture of the note");
    assert!(pictured(400.0, 355.0).is_some(), "no picture of the stamp");
    // No ruling made of the signature's stroke.
    assert!(!raw.rules.iter().any(|r| signature.contains(&r.bbox)), "{:?}", raw.rules);
}

#[test]
fn parallel_ocr_with_automatic_language() {
    if !pdfium_available() || pdf2word_core::ocr::OcrEngine::new(Default::default()).is_err() {
        return;
    }
    let out = std::env::temp_dir().join(format!("pdf2word-test-{}-parallel-ocr.docx", std::process::id()));
    let mut opts = ConvertOptions { ocr_mode: OcrMode::Always, threads: Some(2), ..Default::default() };
    opts.ocr.language = "auto".into();
    let report = convert(&fixture("report.pdf"), &out, &opts, None, &mut |_| {}).expect("conversion failed");
    assert_eq!(report.ocr_pages, vec![1, 2]);
    assert_eq!(report.ocr_language.as_deref(), Some("eng"));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
    let mut doc = String::new();
    zip.by_name("word/document.xml").unwrap().read_to_string(&mut doc).unwrap();
    let t = text(&doc);
    assert!(t.contains("Executive Summary") && t.contains("Outlook"), "{t}");
    // Pages keep their order.
    assert!(t.find("Executive Summary").unwrap() < t.find("Outlook").unwrap());
    let _ = std::fs::remove_file(&out);
}

/// The same PDF gives the same document byte for byte, however often it is
/// converted: ties between equally common styles and sizes used to go the
/// way a randomly seeded hash map listed them.
#[test]
fn conversions_are_reproducible() {
    if !pdfium_available() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdf2word-reproducible-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["fonts.pdf", "report.pdf", "book.pdf", "tables.pdf"] {
        for (mode, ext) in [(LayoutMode::Flow, "docx"), (LayoutMode::Exact, "docx"), (LayoutMode::Flow, "html")] {
            let opts = ConvertOptions { layout_mode: mode, ocr_mode: OcrMode::Never, ..Default::default() };
            let mut first: Option<Vec<u8>> = None;
            for i in 0..4 {
                let out = dir.join(format!("{name}.{i}.{ext}"));
                convert(&fixture(name), &out, &opts, None, &mut |_| {}).unwrap();
                let bytes = std::fs::read(&out).unwrap();
                match &first {
                    None => first = Some(bytes),
                    Some(f) => assert!(*f == bytes, "{name} ({mode:?}, {ext}): conversion {i} differs from the first"),
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
