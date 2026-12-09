//! Formats other than Word: OpenDocument text (ODT), a web page (HTML),
//! Markdown, an e-book (EPUB 3) and an Excel workbook of the detected
//! tables (XLSX). All are written from the same laid-out pages as the
//! DOCX, as flowing text: headings, lists, tables, pictures, links,
//! footnotes and equations carry over; page positions do not.

mod html;
mod markdown;
mod odt;
mod xlsx;

use std::io::{Seek, Write};
use std::path::Path;

use crate::docx::DocMeta;
use crate::model::{Block, ListLevel, MathNode, NumFormat, PageLayout, Paragraph, Picture, Table, TextBox};

pub use html::{write_epub, write_html};
pub use markdown::write_markdown;
pub use odt::write_odt;
pub use xlsx::{number, table_sheets, write_xlsx, NumberLook, Sheet, Value};

/// The kind of file a conversion writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputFormat {
    /// Word (.docx).
    #[default]
    Docx,
    /// OpenDocument text (.odt), for LibreOffice and others.
    Odt,
    /// One web page (.html) with its pictures inside.
    Html,
    /// Markdown (.md) with its pictures in a folder beside it.
    Markdown,
    /// An e-book (.epub, EPUB 3), split into chapters at the top headings.
    Epub,
    /// An Excel workbook (.xlsx): each detected table on a sheet of its own.
    Xlsx,
}

impl OutputFormat {
    pub const ALL: [OutputFormat; 6] = [OutputFormat::Docx, OutputFormat::Odt, OutputFormat::Html, OutputFormat::Markdown, OutputFormat::Epub, OutputFormat::Xlsx];

    /// The format a file name asks for by its extension (Word otherwise).
    pub fn from_path(path: &Path) -> OutputFormat {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "odt" => OutputFormat::Odt,
            "html" | "htm" | "xhtml" => OutputFormat::Html,
            "md" | "markdown" => OutputFormat::Markdown,
            "epub" => OutputFormat::Epub,
            "xlsx" => OutputFormat::Xlsx,
            _ => OutputFormat::Docx,
        }
    }

    /// The usual file extension (without the dot).
    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Docx => "docx",
            OutputFormat::Odt => "odt",
            OutputFormat::Html => "html",
            OutputFormat::Markdown => "md",
            OutputFormat::Epub => "epub",
            OutputFormat::Xlsx => "xlsx",
        }
    }

    /// A short name for menus.
    pub fn label(self) -> &'static str {
        match self {
            OutputFormat::Docx => "Word document (.docx)",
            OutputFormat::Odt => "OpenDocument text (.odt)",
            OutputFormat::Html => "Web page (.html)",
            OutputFormat::Markdown => "Markdown (.md)",
            OutputFormat::Epub => "E-book (.epub)",
            OutputFormat::Xlsx => "Excel workbook, tables only (.xlsx)",
        }
    }
}

impl std::str::FromStr for OutputFormat {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> anyhow::Result<Self> {
        let s = s.trim().trim_start_matches('.').to_ascii_lowercase();
        OutputFormat::ALL
            .into_iter()
            .find(|f| f.extension() == s || (s == "word" && *f == OutputFormat::Docx) || (s == "markdown" && *f == OutputFormat::Markdown) || (s == "excel" && *f == OutputFormat::Xlsx) || (s == "htm" && *f == OutputFormat::Html))
            .ok_or_else(|| anyhow::anyhow!("unknown output format '{s}' (expected docx, odt, html, md, epub or xlsx)"))
    }
}

/// Writes `layouts` in `format` (any but Word) to `path`. Markdown writes
/// its pictures into a folder named after the file (`report_files/`).
pub fn write(format: OutputFormat, path: &Path, layouts: &[PageLayout], meta: &DocMeta) -> anyhow::Result<()> {
    use anyhow::Context;
    let tmp = path.with_extension(format!("{}.part", format.extension()));
    let file = std::fs::File::create(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
    let mut out = std::io::BufWriter::new(file);
    let result = match format {
        OutputFormat::Docx => anyhow::bail!("Word files are written by the DOCX writer"),
        OutputFormat::Odt => write_odt(&mut out, layouts, meta),
        OutputFormat::Html => write_html(&mut out, layouts, meta),
        OutputFormat::Epub => write_epub(&mut out, layouts, meta),
        OutputFormat::Xlsx => write_xlsx(&mut out, layouts, meta),
        OutputFormat::Markdown => {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("document");
            let folder = format!("{stem}_files");
            let pictures = write_markdown(&mut out, layouts, meta, &folder)?;
            if !pictures.is_empty() {
                let dir = path.with_file_name(&folder);
                std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
                for (name, bytes) in pictures {
                    std::fs::write(dir.join(&name), bytes).with_context(|| format!("cannot write {name}"))?;
                }
            }
            Ok(())
        }
    };
    if let Err(e) = result.and_then(|_| out.flush().map_err(anyhow::Error::from)) {
        drop(out);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(out);
    std::fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The document as a sequence of blocks
// ---------------------------------------------------------------------------

/// Something in the flow of the document.
#[derive(Clone, Copy)]
pub(crate) enum Item<'a> {
    Block(&'a Block),
    /// A picture placed beside the text (a figure, not a background).
    Floating(&'a Picture),
    /// Turned or vertical text, or a free-text note.
    TextBox(&'a TextBox),
    /// A new page of the PDF starts (before its first item).
    PageStart,
}

/// The items of the pages in reading order: each page's blocks, then its
/// figures and text boxes. Layout tables (text set in columns) are opened:
/// their cells' blocks follow one another.
pub(crate) fn items(layouts: &[PageLayout]) -> Vec<Item<'_>> {
    fn push<'a>(out: &mut Vec<Item<'a>>, b: &'a Block) {
        match b {
            Block::Table(t) if t.layout_only => {
                for row in &t.rows {
                    for cell in &row.cells {
                        for b in &cell.blocks {
                            push(out, b);
                        }
                    }
                }
            }
            _ => out.push(Item::Block(b)),
        }
    }
    let mut out = Vec::new();
    for page in layouts {
        out.push(Item::PageStart);
        for b in &page.blocks {
            push(&mut out, b);
        }
        for p in page.floating.iter().filter(|p| !p.behind_text && !p.overlay) {
            out.push(Item::Floating(p));
        }
        for t in &page.text_boxes {
            if !t.inlines.is_empty() {
                out.push(Item::TextBox(t));
            }
        }
    }
    out
}

/// The paragraph a text box's text makes.
pub(crate) fn box_paragraph(t: &TextBox) -> Paragraph {
    Paragraph { inlines: t.inlines.clone(), align: t.align, ..Default::default() }
}

/// Every data table of the document (not text set in columns), with the
/// index of its page, including tables inside other tables' cells.
pub(crate) fn data_tables(layouts: &[PageLayout]) -> Vec<(usize, &Table)> {
    fn walk<'a>(page: usize, blocks: &'a [Block], out: &mut Vec<(usize, &'a Table)>) {
        for b in blocks {
            if let Block::Table(t) = b {
                if !t.layout_only {
                    out.push((page, t));
                }
                for row in &t.rows {
                    for cell in &row.cells {
                        walk(page, &cell.blocks, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for l in layouts {
        walk(l.index, &l.blocks, &mut out);
    }
    out
}

/// Where each cell of a table sits: (row, first grid column, columns spanned,
/// rows spanned) for the cells that are not the continuation of a merge.
pub(crate) fn table_grid(t: &Table) -> Vec<Vec<(usize, usize, usize, usize)>> {
    let mut starts: Vec<Vec<(usize, usize)>> = Vec::new();
    for row in &t.rows {
        let mut col = 0;
        let mut r = Vec::new();
        for cell in &row.cells {
            let span = cell.col_span.max(1);
            r.push((col, span));
            col += span;
        }
        starts.push(r);
    }
    let mut out = Vec::new();
    for (ri, row) in t.rows.iter().enumerate() {
        let mut r = Vec::new();
        for (ci, cell) in row.cells.iter().enumerate() {
            if cell.v_merge_continue {
                continue;
            }
            let (col, span) = starts[ri][ci];
            let mut rows = 1;
            if cell.v_merge_start {
                for (rj, later) in t.rows.iter().enumerate().skip(ri + 1) {
                    let below = starts[rj].iter().position(|(c, _)| *c == col).map(|k| &later.cells[k]);
                    if below.is_some_and(|c| c.v_merge_continue) {
                        rows += 1;
                    } else {
                        break;
                    }
                }
            }
            r.push((ci, col, span, rows));
        }
        out.push(r);
    }
    out
}

/// The link of each inline. Spaces between two runs of the same link are
/// part of it (so "our website" stays one link).
pub(crate) fn links(inlines: &[crate::model::Inline]) -> Vec<Option<&str>> {
    use crate::model::Inline;
    fn own(i: &Inline) -> Option<Option<&str>> {
        match i {
            Inline::Text { link, text, .. } if !text.trim().is_empty() => Some(link.as_deref()),
            Inline::Text { .. } | Inline::Tab | Inline::SoftBreak(_) => None,
            _ => Some(None),
        }
    }
    let mut out: Vec<Option<&str>> = Vec::with_capacity(inlines.len());
    for (k, i) in inlines.iter().enumerate() {
        out.push(match own(i) {
            Some(l) => l,
            None => {
                let before = inlines[..k].iter().rev().find_map(own).flatten();
                let after = inlines[k + 1..].iter().find_map(own).flatten();
                match i {
                    Inline::Text { link: Some(l), .. } => Some(l.as_str()),
                    _ if before.is_some() && before == after => before,
                    _ => None,
                }
            }
        });
    }
    out
}

/// A plain text version of some blocks (cells of a workbook, notes).
pub(crate) fn plain_blocks(blocks: &[Block]) -> String {
    let mut parts = Vec::new();
    for b in blocks {
        match b {
            Block::Paragraph(p) => parts.push(p.plain_text().trim().to_string()),
            Block::Table(t) => {
                for row in &t.rows {
                    parts.push(row.cells.iter().map(|c| plain_blocks(&c.blocks)).collect::<Vec<_>>().join("\t"));
                }
            }
            Block::Picture(p) => {
                if let Some(a) = &p.alt {
                    parts.push(a.clone());
                }
            }
            Block::Rule(_) => {}
        }
    }
    parts.retain(|s| !s.is_empty());
    parts.join("\n")
}

/// Whether a paragraph has no text worth writing.
pub(crate) fn is_empty(p: &Paragraph) -> bool {
    p.plain_text().trim().is_empty() && !p.inlines.iter().any(|i| matches!(i, crate::model::Inline::Math(_) | crate::model::Inline::Control { .. } | crate::model::Inline::FootnoteRef(_)))
}

/// Characters escaped for XML text and attributes.
pub(crate) fn xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Characters XML 1.0 does not allow.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            '\u{FFFE}' | '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

pub(crate) fn mime(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        _ => "image/png",
    }
}

/// Names of pictures, numbered in the order they are first written.
#[derive(Default)]
pub(crate) struct Pictures {
    pub files: Vec<(String, Vec<u8>)>,
    seen: std::collections::HashMap<usize, String>,
}

impl Pictures {
    /// The file name of a picture (the same bytes get the same name).
    pub fn name(&mut self, data: &crate::model::ImageData) -> String {
        let key = data.bytes.as_ptr() as usize ^ data.bytes.len();
        if let Some(n) = self.seen.get(&key) {
            return n.clone();
        }
        let name = format!("image{}.{}", self.files.len() + 1, if data.ext == "jpeg" { "jpg" } else { data.ext });
        self.files.push((name.clone(), data.bytes.clone()));
        self.seen.insert(key, name.clone());
        name
    }
}

/// The marker of a list level as CSS and HTML see it: an ordered list
/// (with its `type`), or a bullet.
pub(crate) fn ordered(level: &ListLevel) -> bool {
    level.format != NumFormat::Bullet
}

/// The date and time now (UTC) as ISO 8601, or the time in SOURCE_DATE_EPOCH.
pub(crate) fn now_iso() -> String {
    let secs = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0));
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Writes the files of a zip package: `mimetype` first and stored (as ODF
/// and EPUB want), the rest compressed.
pub(crate) fn write_package<W: Write + Seek>(out: W, mimetype: Option<&str>, files: &[(String, Vec<u8>)]) -> anyhow::Result<()> {
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};
    let mut zip = ZipWriter::new(out);
    let fixed = zip::DateTime::from_date_and_time(2000, 1, 1, 0, 0, 0).unwrap_or_default();
    if let Some(m) = mimetype {
        zip.start_file("mimetype", SimpleFileOptions::default().compression_method(CompressionMethod::Stored).last_modified_time(fixed))?;
        zip.write_all(m.as_bytes())?;
    }
    for (name, bytes) in files {
        let stored = name.ends_with(".png") || name.ends_with(".jpg");
        let method = if stored { CompressionMethod::Stored } else { CompressionMethod::Deflated };
        zip.start_file(name.as_str(), SimpleFileOptions::default().compression_method(method).last_modified_time(fixed))?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Equations
// ---------------------------------------------------------------------------

/// An equation as MathML (presentation markup).
pub(crate) fn mathml(nodes: &[MathNode], display: bool) -> String {
    let mut s = String::from(if display { r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="block">"# } else { r#"<math xmlns="http://www.w3.org/1998/Math/MathML">"# });
    s.push_str("<mrow>");
    mathml_nodes(nodes, &mut s);
    s.push_str("</mrow></math>");
    s
}

thread_local! {
    /// Brackets with one side are written as `<mfenced>` (for LibreOffice).
    static FENCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// An equation as MathML for an office formula object: LibreOffice reads a
/// bracket with only one side (a case distinction) only as `<mfenced>`,
/// which browsers no longer draw.
pub(crate) fn mathml_office(nodes: &[MathNode], display: bool) -> String {
    FENCED.with(|f| f.set(true));
    let s = mathml(nodes, display);
    FENCED.with(|f| f.set(false));
    s
}

fn mrow(nodes: &[MathNode]) -> String {
    let mut s = String::from("<mrow>");
    mathml_nodes(nodes, &mut s);
    s.push_str("</mrow>");
    s
}

fn mathml_nodes(nodes: &[MathNode], s: &mut String) {
    for n in nodes {
        match n {
            MathNode::Run { text, upright, bold, .. } => mathml_run(text, *upright, *bold, s),
            MathNode::Frac { num, den } => {
                s.push_str("<mfrac>");
                s.push_str(&mrow(num));
                s.push_str(&mrow(den));
                s.push_str("</mfrac>");
            }
            MathNode::Script { base, sub, sup } => match (sub, sup) {
                (Some(b), Some(p)) => s.push_str(&format!("<msubsup>{}{}{}</msubsup>", mrow(base), mrow(b), mrow(p))),
                (Some(b), None) => s.push_str(&format!("<msub>{}{}</msub>", mrow(base), mrow(b))),
                (None, Some(p)) => s.push_str(&format!("<msup>{}{}</msup>", mrow(base), mrow(p))),
                (None, None) => s.push_str(&mrow(base)),
            },
            MathNode::Radical { degree: Some(d), body } => s.push_str(&format!("<mroot>{}{}</mroot>", mrow(body), mrow(d))),
            MathNode::Radical { degree: None, body } => s.push_str(&format!("<msqrt>{}</msqrt>", mrow(body))),
            MathNode::Nary { op, sub, sup, body } => {
                let op_el = format!("<mo largeop=\"true\">{}</mo>", xml(&op.to_string()));
                // Integrals take their limits at the side, sums and products above and below.
                let side = matches!(op, '∫' | '∬' | '∭' | '∮' | '∯' | '∰');
                let (both, under, over) = if side { ("msubsup", "msub", "msup") } else { ("munderover", "munder", "mover") };
                match (sub, sup) {
                    (Some(b), Some(p)) => s.push_str(&format!("<{both}>{op_el}{}{}</{both}>", mrow(b), mrow(p))),
                    (Some(b), None) => s.push_str(&format!("<{under}>{op_el}{}</{under}>", mrow(b))),
                    (None, Some(p)) => s.push_str(&format!("<{over}>{op_el}{}</{over}>", mrow(p))),
                    (None, None) => s.push_str(&op_el),
                }
                s.push_str(&mrow(body));
            }
            MathNode::Delim { open, close, body } if (open.is_none() || close.is_none()) && FENCED.with(|f| f.get()) => {
                // A bracket open on one side, as office programs read it.
                let side = |c: &Option<char>| c.map(|c| xml(&c.to_string())).unwrap_or_default();
                s.push_str(&format!("<mfenced open=\"{}\" close=\"{}\" separators=\"\">", side(open), side(close)));
                s.push_str(&mrow(body));
                s.push_str("</mfenced>");
            }
            MathNode::Delim { open, close, body } => {
                s.push_str("<mrow>");
                if let Some(o) = open {
                    s.push_str(&format!("<mo fence=\"true\">{}</mo>", xml(&o.to_string())));
                }
                mathml_nodes(body, s);
                if let Some(c) = close {
                    s.push_str(&format!("<mo fence=\"true\">{}</mo>", xml(&c.to_string())));
                }
                s.push_str("</mrow>");
            }
            MathNode::Matrix { rows, align, .. } => {
                let columns: Vec<&str> = align.chars().map(|c| if c == 'l' { "left" } else if c == 'r' { "right" } else { "center" }).collect();
                s.push_str(&format!("<mtable columnalign=\"{}\">", columns.join(" ")));
                for row in rows {
                    s.push_str("<mtr>");
                    for cell in row {
                        s.push_str(&format!("<mtd>{}</mtd>", mrow(cell)));
                    }
                    s.push_str("</mtr>");
                }
                s.push_str("</mtable>");
            }
        }
    }
}

/// A run of an equation: numbers, letters (one identifier each, or a word
/// set upright such as "sin") and operators.
fn mathml_run(text: &str, upright: bool, bold: bool, s: &mut String) {
    let chars: Vec<char> = text.chars().collect();
    let variant = match (upright, bold) {
        (true, true) => " mathvariant=\"bold\"",
        (false, true) => " mathvariant=\"bold-italic\"",
        (true, false) => " mathvariant=\"normal\"",
        (false, false) => "",
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            s.push_str(&format!("<mn>{}</mn>", xml(&chars[start..i].iter().collect::<String>())));
        } else if c.is_alphabetic() {
            if upright {
                let start = i;
                while i < chars.len() && chars[i].is_alphabetic() {
                    i += 1;
                }
                s.push_str(&format!("<mi{variant}>{}</mi>", xml(&chars[start..i].iter().collect::<String>())));
            } else {
                s.push_str(&format!("<mi{variant}>{}</mi>", xml(&c.to_string())));
                i += 1;
            }
        } else {
            s.push_str(&format!("<mo>{}</mo>", xml(&c.to_string())));
            i += 1;
        }
    }
}

/// An equation as LaTeX (for Markdown).
pub(crate) fn latex(nodes: &[MathNode]) -> String {
    let mut s = String::new();
    for n in nodes {
        match n {
            MathNode::Run { text, upright, bold, .. } => {
                let mut t = String::new();
                for c in text.chars() {
                    match c {
                        '{' | '}' | '#' | '%' | '&' | '_' | '$' => {
                            t.push('\\');
                            t.push(c);
                        }
                        '\\' => t.push_str("\\backslash "),
                        '^' => t.push_str("\\hat{}"),
                        '−' => t.push('-'),
                        '×' => t.push_str("\\times "),
                        '·' | '⋅' => t.push_str("\\cdot "),
                        '≤' => t.push_str("\\le "),
                        '≥' => t.push_str("\\ge "),
                        '≠' => t.push_str("\\ne "),
                        '∞' => t.push_str("\\infty "),
                        '→' => t.push_str("\\to "),
                        '±' => t.push_str("\\pm "),
                        c => t.push(c),
                    }
                }
                let word = text.chars().filter(|c| c.is_alphabetic()).count() > 1;
                match (*upright && word, *bold) {
                    (true, true) => s.push_str(&format!("\\mathbf{{{t}}}")),
                    (true, false) => s.push_str(&format!("\\mathrm{{{t}}}")),
                    (false, true) => s.push_str(&format!("\\boldsymbol{{{t}}}")),
                    (false, false) => s.push_str(&t),
                }
            }
            MathNode::Frac { num, den } => s.push_str(&format!("\\frac{{{}}}{{{}}}", latex(num), latex(den))),
            MathNode::Script { base, sub, sup } => {
                s.push_str(&format!("{{{}}}", latex(base)));
                if let Some(b) = sub {
                    s.push_str(&format!("_{{{}}}", latex(b)));
                }
                if let Some(p) = sup {
                    s.push_str(&format!("^{{{}}}", latex(p)));
                }
            }
            MathNode::Radical { degree: Some(d), body } => s.push_str(&format!("\\sqrt[{}]{{{}}}", latex(d), latex(body))),
            MathNode::Radical { degree: None, body } => s.push_str(&format!("\\sqrt{{{}}}", latex(body))),
            MathNode::Nary { op, sub, sup, body } => {
                let name = match op {
                    '∑' => "\\sum".to_string(),
                    '∏' => "\\prod".to_string(),
                    '∐' => "\\coprod".to_string(),
                    '∫' => "\\int".to_string(),
                    '∬' => "\\iint".to_string(),
                    '∭' => "\\iiint".to_string(),
                    '∮' => "\\oint".to_string(),
                    '⋃' => "\\bigcup".to_string(),
                    '⋂' => "\\bigcap".to_string(),
                    c => c.to_string(),
                };
                s.push_str(&name);
                if let Some(b) = sub {
                    s.push_str(&format!("_{{{}}}", latex(b)));
                }
                if let Some(p) = sup {
                    s.push_str(&format!("^{{{}}}", latex(p)));
                }
                s.push(' ');
                s.push_str(&latex(body));
            }
            MathNode::Delim { open, close, body } => {
                let side = |c: Option<char>| match c {
                    None => ".".to_string(),
                    Some('{') => "\\{".to_string(),
                    Some('}') => "\\}".to_string(),
                    Some('⟨') => "\\langle".to_string(),
                    Some('⟩') => "\\rangle".to_string(),
                    Some('‖') => "\\|".to_string(),
                    Some(c) => c.to_string(),
                };
                s.push_str(&format!("\\left{} {} \\right{}", side(*open), latex(body), side(*close)));
            }
            MathNode::Matrix { rows, align, .. } => {
                let cols = rows.iter().map(|r| r.len()).max().unwrap_or(1);
                let spec: String = (0..cols).map(|i| align.chars().nth(i).filter(|c| matches!(c, 'l' | 'c' | 'r')).unwrap_or('c')).collect();
                let body: Vec<String> = rows.iter().map(|r| r.iter().map(|c| latex(c)).collect::<Vec<_>>().join(" & ")).collect();
                s.push_str(&format!("\\begin{{array}}{{{spec}}} {} \\end{{array}}", body.join(" \\\\ ")));
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_from_names_and_paths() {
        assert_eq!(OutputFormat::from_path(Path::new("a/b.ODT")), OutputFormat::Odt);
        assert_eq!(OutputFormat::from_path(Path::new("b.htm")), OutputFormat::Html);
        assert_eq!(OutputFormat::from_path(Path::new("b.pdf.docx")), OutputFormat::Docx);
        assert_eq!(OutputFormat::from_path(Path::new("b")), OutputFormat::Docx);
        assert_eq!("markdown".parse::<OutputFormat>().unwrap(), OutputFormat::Markdown);
        assert_eq!(".epub".parse::<OutputFormat>().unwrap(), OutputFormat::Epub);
        assert!("pages".parse::<OutputFormat>().is_err());
    }

    #[test]
    fn base64_and_dates() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        std::env::set_var("SOURCE_DATE_EPOCH", "1767225600");
        assert_eq!(now_iso(), "2026-01-01T00:00:00Z");
    }

    #[test]
    fn equations_as_mathml_and_latex() {
        let run = |t: &str| MathNode::Run { text: t.into(), upright: false, bold: false, size: 10.0 };
        let eq = vec![MathNode::Frac { num: vec![run("x+1")], den: vec![MathNode::Script { base: vec![run("y")], sub: None, sup: vec![run("2")].into() }] }];
        let m = mathml(&eq, false);
        assert!(m.contains("<mfrac><mrow><mi>x</mi><mo>+</mo><mn>1</mn></mrow><mrow><msup><mrow><mi>y</mi></mrow><mrow><mn>2</mn></mrow></msup></mrow></mfrac>"), "{m}");
        assert_eq!(latex(&eq), "\\frac{x+1}{{y}^{2}}");
        let sum = vec![MathNode::Nary { op: '∑', sub: Some(vec![run("i=1")]), sup: Some(vec![run("n")]), body: vec![run("i")] }];
        assert!(mathml(&sum, true).contains("<munderover><mo largeop=\"true\">∑</mo>"));
        assert_eq!(latex(&sum), "\\sum_{i=1}^{n} i");
    }
}
