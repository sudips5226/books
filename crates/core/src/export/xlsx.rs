//! An Excel workbook (.xlsx) of the document's tables: one sheet for each
//! table, numbers as numbers.

use std::fmt::Write as _;
use std::io::{Seek, Write};

use super::{data_tables, plain_blocks, table_grid, xml};
use crate::docx::DocMeta;
use crate::model::PageLayout;

/// How a number is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberLook {
    General,
    /// With thousands separators: whole, or with two decimals.
    Thousands,
    ThousandsDecimal,
    /// A percentage (the value is the fraction): whole, or with two decimals.
    Percent,
    PercentDecimal,
}

/// What a cell of a sheet holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Empty,
    Number(f64, NumberLook),
    Text(String),
}

/// A table as a sheet of a workbook.
#[derive(Clone, Debug)]
pub struct Sheet {
    pub name: String,
    /// The PDF page the table is on (0-based).
    pub page: usize,
    pub rows: Vec<Vec<Value>>,
    /// Merged cells: (first row, first column, last row, last column).
    pub merges: Vec<(usize, usize, usize, usize)>,
    /// Widths of the columns in characters.
    pub widths: Vec<f32>,
    pub header_rows: usize,
    pub right_to_left: bool,
}

/// A cell's text read as a number, if it is one: thousands separators,
/// currency signs, percentages, a minus sign or brackets for negatives.
/// Codes with leading zeros, and very long digit strings, stay text.
pub fn number(s: &str) -> Option<(f64, NumberLook)> {
    let mut t = s.trim().replace(['\u{2212}', '\u{2013}'], "-");
    if t.is_empty() || t.len() > 40 {
        return None;
    }
    let mut negative = false;
    if t.starts_with('(') && t.ends_with(')') {
        negative = true;
        t = t[1..t.len() - 1].trim().to_string();
    }
    if let Some(rest) = t.strip_prefix('-') {
        negative = !negative;
        t = rest.trim_start().to_string();
    } else if let Some(rest) = t.strip_prefix('+') {
        t = rest.trim_start().to_string();
    }
    for sign in ['$', '€', '£', '¥', '₹'] {
        if let Some(rest) = t.strip_prefix(sign) {
            t = rest.trim_start().to_string();
        } else if let Some(rest) = t.strip_suffix(sign) {
            t = rest.trim_end().to_string();
        }
    }
    if let Some(rest) = t.strip_prefix('-') {
        negative = !negative;
        t = rest.to_string();
    }
    let percent = t.ends_with('%');
    if percent {
        t = t[..t.len() - 1].trim_end().to_string();
    }
    if t.is_empty() || !t.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let grouped = t.contains(',');
    if grouped {
        // 1,234 or 12,345,678.90: groups of three after the first.
        let (whole, _) = t.split_once('.').unwrap_or((&t, ""));
        let groups: Vec<&str> = whole.split(',').collect();
        if groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3) {
            return None;
        }
        t = t.replace(',', "");
    }
    if !t.chars().all(|c| c.is_ascii_digit() || c == '.') || t.matches('.').count() > 1 {
        return None;
    }
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    if digits > 15 || (t.len() > 1 && t.starts_with('0') && !t.starts_with("0.")) {
        return None;
    }
    let mut v: f64 = t.parse().ok()?;
    if negative {
        v = -v;
    }
    let decimals = t.split_once('.').map(|(_, d)| d.len()).unwrap_or(0);
    let look = match (percent, grouped, decimals) {
        (true, _, 0) => NumberLook::Percent,
        (true, _, _) => NumberLook::PercentDecimal,
        (false, true, 0) => NumberLook::Thousands,
        (false, true, 2) => NumberLook::ThousandsDecimal,
        _ => NumberLook::General,
    };
    if percent {
        v /= 100.0;
    }
    Some((v, look))
}

/// The document's tables as sheets.
pub fn table_sheets(layouts: &[PageLayout]) -> Vec<Sheet> {
    let mut sheets = Vec::new();
    for (k, (page, t)) in data_tables(layouts).into_iter().enumerate() {
        let grid = table_grid(t);
        let cols = grid.iter().flat_map(|r| r.iter().map(|&(_, c, s, _)| c + s)).max().unwrap_or(0).max(t.col_widths.len());
        let mut rows = vec![vec![Value::Empty; cols]; t.rows.len()];
        let mut merges = Vec::new();
        let mut longest = vec![0usize; cols];
        for (ri, r) in grid.iter().enumerate() {
            for &(ci, col, span, nrows) in r {
                let text = plain_blocks(&t.rows[ri].cells[ci].blocks);
                if span == 1 {
                    longest[col] = longest[col].max(text.lines().map(|l| l.chars().count()).max().unwrap_or(0));
                }
                rows[ri][col] = if text.is_empty() {
                    Value::Empty
                } else if let Some((v, look)) = (ri >= t.header_rows).then(|| number(&text)).flatten() {
                    Value::Number(v, look)
                } else {
                    Value::Text(text)
                };
                if span > 1 || nrows > 1 {
                    merges.push((ri, col, ri + nrows - 1, col + span - 1));
                }
            }
        }
        let widths = (0..cols)
            .map(|c| {
                let from_pdf = t.col_widths.get(c).copied().unwrap_or(0.0) / 5.25;
                from_pdf.max(longest[c] as f32 * 1.1 + 1.0).clamp(6.0, 80.0)
            })
            .collect();
        let name: String = format!("Table {} (p. {})", k + 1, page + 1).chars().take(31).collect();
        sheets.push(Sheet { name, page, rows, merges, widths, header_rows: t.header_rows.min(t.rows.len()), right_to_left: t.bidi });
    }
    sheets
}

/// The column letters of a column (0 → A, 26 → AA).
fn column(mut c: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn sheet_xml(s: &Sheet, first: bool) -> String {
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetViews><sheetView workbookViewId="0""#);
    if first {
        x.push_str(r#" tabSelected="1""#);
    }
    if s.right_to_left {
        x.push_str(r#" rightToLeft="1""#);
    }
    if s.header_rows > 0 && s.rows.len() > s.header_rows {
        let _ = write!(x, r#"><pane ySplit="{h}" topLeftCell="A{}" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews>"#, s.header_rows + 1, h = s.header_rows);
    } else {
        x.push_str("/></sheetViews>");
    }
    x.push_str(r#"<sheetFormatPr defaultRowHeight="15"/>"#);
    if !s.widths.is_empty() {
        x.push_str("<cols>");
        for (i, w) in s.widths.iter().enumerate() {
            let _ = write!(x, r#"<col min="{n}" max="{n}" width="{w:.1}" customWidth="1"/>"#, n = i + 1);
        }
        x.push_str("</cols>");
    }
    x.push_str("<sheetData>");
    for (ri, row) in s.rows.iter().enumerate() {
        let _ = write!(x, r#"<row r="{}">"#, ri + 1);
        let head = ri < s.header_rows;
        for (ci, v) in row.iter().enumerate() {
            let r = format!("{}{}", column(ci), ri + 1);
            match v {
                Value::Empty if head => {
                    let _ = write!(x, r#"<c r="{r}" s="1"/>"#);
                }
                Value::Empty => {}
                Value::Number(n, look) => {
                    let style = match look {
                        NumberLook::General => 0,
                        NumberLook::Thousands => 2,
                        NumberLook::ThousandsDecimal => 3,
                        NumberLook::Percent => 4,
                        NumberLook::PercentDecimal => 5,
                    };
                    let _ = write!(x, r#"<c r="{r}" s="{style}"><v>{n}</v></c>"#);
                }
                Value::Text(t) => {
                    let style = if head { 1 } else if t.contains('\n') { 6 } else { 0 };
                    let _ = write!(x, r#"<c r="{r}" s="{style}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, xml(t));
                }
            }
        }
        x.push_str("</row>");
    }
    x.push_str("</sheetData>");
    if !s.merges.is_empty() {
        let _ = write!(x, r#"<mergeCells count="{}">"#, s.merges.len());
        for &(r0, c0, r1, c1) in &s.merges {
            let _ = write!(x, r#"<mergeCell ref="{}{}:{}{}"/>"#, column(c0), r0 + 1, column(c1), r1 + 1);
        }
        x.push_str("</mergeCells>");
    }
    x.push_str(r#"<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>"#);
    x
}

const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font><font><b/><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="7"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1" applyAlignment="1"><alignment wrapText="1" vertical="top"/></xf><xf numFmtId="3" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="4" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="9" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="10" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyAlignment="1"><alignment wrapText="1" vertical="top"/></xf></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#;

/// Writes the document's tables as a workbook, one sheet for each table.
pub fn write_xlsx<W: Write + Seek>(out: W, layouts: &[PageLayout], meta: &DocMeta) -> anyhow::Result<()> {
    let sheets = table_sheets(layouts);
    if sheets.is_empty() {
        anyhow::bail!("the document has no tables to put in a workbook");
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut types = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>"#);
    let mut workbook = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><bookViews><workbookView/></bookViews><sheets>"#);
    let mut rels = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (i, s) in sheets.iter().enumerate() {
        let n = i + 1;
        let _ = write!(types, r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#);
        let _ = write!(workbook, r#"<sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#, xml(&s.name));
        let _ = write!(rels, r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#);
        files.push((format!("xl/worksheets/sheet{n}.xml"), sheet_xml(s, i == 0).into_bytes()));
    }
    types.push_str("</Types>");
    workbook.push_str("</sheets></workbook>");
    let _ = write!(rels, r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#, sheets.len() + 1);
    let root = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#;
    let mut core = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">"#);
    if let Some(t) = meta.title.as_deref().filter(|t| !t.trim().is_empty()) {
        let _ = write!(core, "<dc:title>{}</dc:title>", xml(t));
    }
    if let Some(a) = &meta.author {
        let _ = write!(core, "<dc:creator>{}</dc:creator>", xml(a));
    }
    let _ = write!(core, r#"<dcterms:created xsi:type="dcterms:W3CDTF">{}</dcterms:created></cp:coreProperties>"#, super::now_iso());
    let app = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>pdf2word</Application></Properties>"#;
    let mut all = vec![
        ("[Content_Types].xml".to_string(), types.into_bytes()),
        ("_rels/.rels".to_string(), root.as_bytes().to_vec()),
        ("docProps/core.xml".to_string(), core.into_bytes()),
        ("docProps/app.xml".to_string(), app.as_bytes().to_vec()),
        ("xl/workbook.xml".to_string(), workbook.into_bytes()),
        ("xl/_rels/workbook.xml.rels".to_string(), rels.into_bytes()),
        ("xl/styles.xml".to_string(), STYLES.as_bytes().to_vec()),
    ];
    all.extend(files);
    super::write_package(out, None, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_as_numbers() {
        assert_eq!(number("1,234"), Some((1234.0, NumberLook::Thousands)));
        assert_eq!(number("$1,234.50"), Some((1234.5, NumberLook::ThousandsDecimal)));
        assert_eq!(number("(12.5)"), Some((-12.5, NumberLook::General)));
        assert_eq!(number("−3"), Some((-3.0, NumberLook::General)));
        assert_eq!(number("45%"), Some((0.45, NumberLook::Percent)));
        assert_eq!(number("0.25"), Some((0.25, NumberLook::General)));
        assert_eq!(number("12,34"), None);
        assert_eq!(number("007"), None);
        assert_eq!(number("2024-01-05"), None);
        assert_eq!(number("A12"), None);
        assert_eq!(number("1234567890123456789"), None);
        assert_eq!(column(0), "A");
        assert_eq!(column(25), "Z");
        assert_eq!(column(26), "AA");
        assert_eq!(column(701), "ZZ");
        assert_eq!(column(702), "AAA");
    }
}
