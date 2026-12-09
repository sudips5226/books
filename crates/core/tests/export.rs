//! Conversions to the formats other than Word: OpenDocument text, web pages,
//! Markdown, EPUB e-books and Excel workbooks of the tables. They need the
//! PDFium library; when it cannot be found the tests are skipped.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use pdf2word_core::export::OutputFormat;
use pdf2word_core::{convert, ConvertOptions, OcrMode};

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

/// A folder of its own for each conversion (tests run in parallel).
fn folder() -> PathBuf {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("pdf2word-export-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn options() -> ConvertOptions {
    ConvertOptions { ocr_mode: OcrMode::Never, ..Default::default() }
}

/// Converts a fixture to a file named `out` in a new folder; returns its path.
fn convert_to(name: &str, out: &str) -> PathBuf {
    let path = folder().join(out);
    convert(&fixture(name), &path, &options(), None, &mut |_| {}).expect("conversion failed");
    path
}

/// The files of a zip package, in order.
fn package(path: &Path) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut f = zip.by_index(i).unwrap();
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes).unwrap();
            (f.name().to_string(), bytes)
        })
        .collect()
}

fn texts(files: &[(String, Vec<u8>)]) -> HashMap<String, String> {
    files.iter().filter_map(|(n, b)| String::from_utf8(b.clone()).ok().map(|s| (n.clone(), s))).collect()
}

/// Checks that XML is well formed: every element closed in order.
fn well_formed(name: &str, xml: &str) {
    let mut stack: Vec<&str> = Vec::new();
    let mut rest = xml;
    while let Some(k) = rest.find('<') {
        rest = &rest[k..];
        if rest.starts_with("<!--") {
            rest = &rest[rest.find("-->").expect("comment not closed") + 3..];
            continue;
        }
        let end = rest.find('>').unwrap_or_else(|| panic!("{name}: tag not closed"));
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let name_of = |t: &'_ str| t.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_string();
        if let Some(closing) = tag.strip_prefix('/') {
            let open = stack.pop().unwrap_or_else(|| panic!("{name}: </{closing}> closes nothing"));
            assert_eq!(name_of(open), closing.trim(), "{name}: <{open}> closed by </{closing}>");
        } else if !tag.ends_with('/') {
            stack.push(tag);
        }
        assert!(!tag.contains('<'), "{name}: '<' inside a tag");
    }
    assert!(stack.is_empty(), "{name}: not closed: {stack:?}");
}

#[test]
fn web_pages_keep_headings_lists_tables_links_and_pictures() {
    if !pdfium_available() {
        return;
    }
    let path = convert_to("report.pdf", "report.html");
    let html = std::fs::read_to_string(&path).unwrap();
    well_formed("report.html", html.trim_start_matches("<!DOCTYPE html>"));
    assert!(html.starts_with("<!DOCTYPE html>\n<html lang=\"en\">"), "{}", &html[..80]);
    // Headings without the bold they are set in, the list, the table with
    // its header row and merged cell, the pictures inside the page.
    assert!(html.contains(r#"<h1 id="h1" style="text-align:center"><span style="color:#1F4E79">Quarterly Business Report</span></h1>"#), "title heading");
    assert!(html.contains("<h2") && html.contains(">1. Executive Summary</h2>"));
    assert_eq!(html.matches("<li>").count(), 3, "three points");
    assert!(html.contains("<thead>") && html.contains(r#"<td colspan="2">Not reported</td>"#));
    assert_eq!(html.matches("<img src=\"data:image/png;base64,").count(), 2);
    // A link over two words stays one link; scripts are raised and lowered.
    assert!(html.contains(r#"<a href="https://example.com/report">"#));
    assert_eq!(html.matches("<a href=\"https://example.com/report\">").count(), 1);
    assert!(html.contains("<sup>2</sup>") && html.contains("<sub>2</sub>"));
    assert!(html.contains("<strong>bold</strong>") && html.contains("<em>italic</em>"));
}

#[test]
fn web_pages_write_equations_as_mathml_and_notes_at_the_end() {
    if !pdfium_available() {
        return;
    }
    let html = std::fs::read_to_string(convert_to("math.pdf", "math.html")).unwrap();
    well_formed("math.html", html.trim_start_matches("<!DOCTYPE html>"));
    assert!(html.contains(r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="block">"#));
    assert!(html.contains("<mfrac>") && html.contains("<msqrt>") && html.contains("<mtable"));
    let html = std::fs::read_to_string(convert_to("structure.pdf", "structure.html")).unwrap();
    well_formed("structure.html", html.trim_start_matches("<!DOCTYPE html>"));
    assert!(html.contains(r##"<a class="noteref" id="noteref1" href="#note1">1</a>"##));
    assert!(html.contains(r#"<li id="note6">"#) && html.contains("Explanation of the second claim on page 3."));
    // Nested lists: a lettered list inside each numbered one.
    assert_eq!(html.matches(r#"<ol type="a">"#).count(), 3);
}

#[test]
fn markdown_has_lists_tables_notes_links_and_picture_files() {
    if !pdfium_available() {
        return;
    }
    let md = std::fs::read_to_string(convert_to("structure.pdf", "structure.md")).unwrap();
    assert!(md.contains("\n1. First numbered item on page 1\n2. Second numbered item on page 1\n   1. Nested letter item on page 1\n"), "{md}");
    assert!(md.contains("needs a source[^1]") && md.contains("\n[^6]: Explanation of the second claim on page 3."), "{md}");

    let path = convert_to("report.pdf", "quarterly report.md");
    let md = std::fs::read_to_string(&path).unwrap();
    assert!(md.contains("\n# Quarterly Business Report\n"), "{md}");
    assert!(md.contains("Visit [our website](https://example.com/report) for details."), "{md}");
    assert!(md.contains("E = mc<sup>2</sup>") && md.contains("**bold**") && md.contains("*italic*"), "{md}");
    assert!(md.contains("- Revenue grew by 12%"), "{md}");
    // The pictures are files in a folder beside the text; the table with a
    // merged cell is HTML.
    assert!(md.contains("![](quarterly%20report_files/image1.png)"), "{md}");
    let pictures = path.with_file_name("quarterly report_files");
    assert!(pictures.join("image1.png").is_file() && pictures.join("image2.png").is_file());
    assert!(md.contains(r#"<td colspan="2">Not reported</td>"#), "{md}");

    let md = std::fs::read_to_string(convert_to("tables.pdf", "tables.md")).unwrap();
    assert!(md.contains("| **Method** | **Accuracy** | **Recall** | **F1** | **Time (s)** |\n|---|---|---|---|---|\n| Baseline | 0.812 |"), "{md}");

    let md = std::fs::read_to_string(convert_to("math.pdf", "math.md")).unwrap();
    assert!(md.contains("$$\nx=\\frac{-b\\pm \\sqrt{{b}^{2}-4ac}}{2a}\n$$"), "{md}");
    assert!(md.contains("$E=m{c}^{2}$"), "{md}");
}

#[test]
fn e_books_have_chapters_contents_and_notes() {
    if !pdfium_available() {
        return;
    }
    let files = package(&convert_to("book.pdf", "book.epub"));
    // The type first and uncompressed, as readers look for it.
    assert_eq!(files[0], ("mimetype".to_string(), b"application/epub+zip".to_vec()));
    let t = texts(&files);
    for (name, text) in &t {
        if name.ends_with(".xhtml") || name.ends_with(".opf") || name.ends_with(".xml") {
            well_formed(name, text);
        }
    }
    assert!(t["META-INF/container.xml"].contains(r#"full-path="OEBPS/content.opf""#));
    let opf = &t["OEBPS/content.opf"];
    assert!(opf.contains("<dc:title>Survey notes</dc:title>") && opf.contains("<dc:language>en</dc:language>"));
    assert!(opf.contains(r#"<meta property="dcterms:modified">"#));
    assert_eq!(opf.matches("<itemref").count(), 2, "a chapter for each part");
    let nav = &t["OEBPS/nav.xhtml"];
    assert!(nav.contains(r#"<a href="chapter1.xhtml#_Toc00000">Early Measurements</a><ol>"#), "{nav}");
    assert!(nav.contains(r#"<a href="chapter2.xhtml#_Toc00006">Inland Sites</a>"#), "{nav}");
    assert!(t["OEBPS/chapter2.xhtml"].contains(r#"<h1 id="_Toc00004">Later Surveys</h1>"#));

    // Notes on a page of their own, with links there and back.
    let t = texts(&package(&convert_to("structure.pdf", "structure.epub")));
    let notes = &t["OEBPS/notes.xhtml"];
    well_formed("notes.xhtml", notes);
    assert!(notes.contains(r##"<li id="note1">Source for the first fact on page 1. <a href="chapter1.xhtml#noteref1">↩</a></li>"##), "{notes}");
    assert!(t["OEBPS/chapter1.xhtml"].contains(r#"href="notes.xhtml#note1""#));
    assert!(t["OEBPS/content.opf"].contains(r#"<itemref idref="notes" linear="no"/>"#));
}

#[test]
fn opendocument_text_has_styles_lists_tables_pictures_and_formulas() {
    if !pdfium_available() {
        return;
    }
    let files = package(&convert_to("report.pdf", "report.odt"));
    assert_eq!(files[0], ("mimetype".to_string(), b"application/vnd.oasis.opendocument.text".to_vec()));
    let t = texts(&files);
    for name in ["content.xml", "styles.xml", "meta.xml", "META-INF/manifest.xml"] {
        well_formed(name, &t[name]);
    }
    let content = &t["content.xml"];
    assert!(content.contains(r#"text:outline-level="1">"#) && content.contains(">Quarterly Business Report</text:span></text:h>"));
    assert!(content.contains("<text:list xml:id=\"list1\" text:style-name=\"L"));
    assert!(content.contains(r#"table:number-columns-spanned="2""#) && content.contains("<table:covered-table-cell/>"));
    assert!(content.contains("<table:table-header-rows>"));
    assert!(content.contains(r#"<text:a xlink:type="simple" xlink:href="https://example.com/report">"#));
    assert!(content.contains(r#"style:text-position="super 58%""#) || content.contains(r#"% 100%""#));
    assert!(content.contains(r#"<draw:image xlink:href="Pictures/image1.png""#));
    assert!(t["META-INF/manifest.xml"].contains(r#"manifest:full-path="Pictures/image2.png""#));
    assert!(files.iter().any(|(n, b)| n == "Pictures/image2.png" && b.starts_with(b"\x89PNG")));
    assert!(t["styles.xml"].contains(r#"<style:page-layout-properties fo:page-width="595.28pt" fo:page-height="841.89pt""#), "{}", t["styles.xml"]);

    // Equations are formula objects; a case distinction (a brace with no
    // closing side) is one LibreOffice reads.
    let files = package(&convert_to("math.pdf", "math.odt"));
    let t = texts(&files);
    let objects: Vec<&String> = t.keys().filter(|n| n.starts_with("Object ") && n.ends_with("/content.xml")).collect();
    assert!(objects.len() >= 6, "{objects:?}");
    assert!(t["META-INF/manifest.xml"].contains(r#"manifest:full-path="Object 1/" manifest:version="1.3" manifest:media-type="application/vnd.oasis.opendocument.formula""#));
    assert!(t.values().any(|s| s.contains(r#"<mfenced open="{" close="" separators="">"#)));
    assert!(t["content.xml"].contains(r#"<draw:object xlink:href="./Object 1""#));

    // Right-to-left lists keep their direction and Hebrew letters.
    let t = texts(&package(&convert_to("rtl-lists.pdf", "rtl.odt")));
    assert!(t["content.xml"].contains(r#"style:writing-mode="rl-tb""#));
    assert!(t["content.xml"].contains("א, ב, ג, ..."), "Hebrew lettered level");
    // And footnotes are notes.
    let t = texts(&package(&convert_to("structure.pdf", "structure.odt")));
    assert!(t["content.xml"].contains(r#"<text:note text:id="ftn1" text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p text:style-name="Footnote">"#));
}

#[test]
fn workbooks_have_a_sheet_for_each_table_with_numbers() {
    if !pdfium_available() {
        return;
    }
    let t = texts(&package(&convert_to("tables.pdf", "tables.xlsx")));
    let workbook = &t["xl/workbook.xml"];
    assert!(workbook.contains(r#"<sheet name="Table 1 (p. 1)" sheetId="1" r:id="rId1"/>"#), "{workbook}");
    assert_eq!(workbook.matches("<sheet ").count(), 3, "{workbook}");
    for (name, text) in &t {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            well_formed(name, text);
        }
    }
    let sheet = &t["xl/worksheets/sheet1.xml"];
    // A bold header row that stays in view; numbers as numbers.
    assert!(sheet.contains(r#"<c r="A1" s="1" t="inlineStr"><is><t xml:space="preserve">Method</t></is></c>"#), "{sheet}");
    assert!(sheet.contains(r#"<pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/>"#));
    assert!(sheet.contains(r#"<c r="B2" s="0"><v>0.812</v></c>"#), "{sheet}");

    let t = texts(&package(&convert_to("report.pdf", "report.xlsx")));
    let sheet = &t["xl/worksheets/sheet1.xml"];
    assert!(sheet.contains(r#"<c r="B2" s="2"><v>1200</v></c>"#), "thousands kept as a number: {sheet}");
    assert!(sheet.contains(r#"<mergeCell ref="B4:C4"/>"#), "{sheet}");
    assert!(sheet.contains("Not reported"));

    // A document without tables makes no workbook (and leaves no file).
    let path = folder().join("structure.xlsx");
    let err = convert(&fixture("structure.pdf"), &path, &options(), None, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("no tables"), "{err}");
    assert!(!path.exists() && !path.with_extension("xlsx.part").exists());
}

#[test]
fn the_format_option_wins_over_the_extension() {
    if !pdfium_available() {
        return;
    }
    let path = folder().join("invoice.out");
    let opts = ConvertOptions { format: Some(OutputFormat::Html), ..options() };
    convert(&fixture("invoice.pdf"), &path, &opts, None, &mut |_| {}).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with("<!DOCTYPE html>"));
    assert_eq!(OutputFormat::from_path(Path::new("x.markdown")), OutputFormat::Markdown);
    assert_eq!(OutputFormat::from_path(Path::new("x.pdf.docx")), OutputFormat::Docx);
}
