//! Editing the text of a PDF.
//!
//! PDFium finds the text of a page (objects, also inside form XObjects, with
//! their fonts, positions and characters); runs, lines and paragraphs are
//! built from them. The edits are made in the content streams: only the
//! operators that draw the edited text are rewritten, and everything else
//! stays byte for byte as it was. (PDFium can regenerate a page's content,
//! but it drops the kerning of every other line on the page while doing so.)
//!
//! New text keeps the PDF's own font when the font is known to have the
//! glyphs: learned from the characters it draws in the document, read from
//! its embedded program, or any character of a font that is not embedded.
//! Otherwise a matching installed font is shaped (kerning, ligatures,
//! right-to-left and complex scripts) and embedded as a subset.
//!
//! Edits are saved as incremental updates (fast for big files); [`compact`]
//! rewrites a file without its earlier revisions.

mod access;
mod pdfua;
mod annots;
mod comments;
mod compare;
mod compose;
mod conform;
mod fields;
mod content;
mod flow;
mod fontmatch;
mod fonts;
mod history;
pub(crate) mod lazy;
mod links;
mod objects;
mod quality;
mod trials;
mod tables;
mod search;
mod scans;
mod shrink;
mod sign;
mod tags;
mod typeset;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use lopdf::{Dictionary, Object, ObjectId, Stream};
use pdfium_render::prelude::*;

use content::{apply, apply_vec, fmt, fmt_mat, invert, mul, neutralize, quote_prefix, resume, tj_ops, translate, write_name, x_scale, Mat, Scan, Show, Tok, IDENTITY};
use fonts::{deref, encode_in_font, fallback_pieces, fallback_text, installed_variant, is_rtl, needs_shaping, pieces_advance, resource_fonts, split_codes, Ctx, FontMeta, Piece};
use objects::{group_lines, group_lines_of, group_paragraphs, group_runs, page_objects, run_geom, run_text, Line, PObj, PageObjects, Para, RunGeom, Src};

pub use access::{accessibility, apply_access, auto_tag, AccessChange, AccessInfo, AccessIssue, AutoTagReport, Severity, StructElem, ROLES};
pub use pdfua::{check_pdfua, mark_pdfua, pdfua_report, UaIssue, UaReport, STANDARD_TYPES};
pub use objects::{Align, ObjPath};
pub use annots::{annotation_texts, AnnotItem, AnnotKind};
pub use comments::{comment_summary, page_comments, CommentChange, CommentItem, CommentKind, MarkupKind, ReviewState};
pub use compare::{compare_pdfs, mark_changes, Change, ChangeKind, Comparison, PageComparison};
pub use conform::{document_status, DocumentStatus};
pub use history::{History, Step};
#[doc(hidden)]
pub use lazy::read_all_for_test;
pub use links::{page_links, LinkChange, LinkItem, LinkTarget};
pub use quality::{check_edits, EditQuality, PageQuality};
pub use trials::{edit_trials, EditTrial};
pub use scans::{make_searchable, scan_replace, scanned_text, HiddenWord, ScanBox, ScanWord, SearchableOptions, SearchableReport};
pub use fields::{add_form_fields, FieldKind, NewField};
pub use shrink::{shrink_pdf, ShrinkOptions, ShrinkReport};
pub use sign::{sign_pdf, verify_signatures, CertInfo, SignOptions, SignatureCheck};
pub use search::{dictionaries, personal_words_path, spell_check, Misspelling, SpellCheck, Speller, StyleFilter};
pub use tables::{TableCell, TableInfo};

use crate::extract::PageTransform;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Splits text into columns of vertical writing of at most `per` letters
/// (a `\n` starts a new column). A closing mark, a small kana or a
/// prolonged-sound mark does not start a column: it hangs at the end of the
/// one before; an opening bracket does not end a column: it moves on to the
/// next.
pub fn vertical_columns(text: &str, per: usize) -> Vec<String> {
    let no_start = |c: char| "、。，．,.・：；？！?!ー）〕］｝〉》」』】〙〗ゝゞぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ々…‥".contains(c);
    let no_end = |c: char| "（〔［｛〈《「『【〘〖".contains(c);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let chars: Vec<char> = para.chars().collect();
        let mut i = 0;
        if chars.is_empty() {
            out.push(String::new());
            continue;
        }
        while i < chars.len() {
            let mut end = (i + per.max(1)).min(chars.len());
            // Hang closing marks on this column (at most two).
            let mut hang = 0;
            while end < chars.len() && no_start(chars[end]) && hang < 2 {
                end += 1;
                hang += 1;
            }
            // An opening bracket at the end goes on to the next column.
            while end < chars.len() && end > i + 1 && no_end(chars[end - 1]) {
                end -= 1;
            }
            out.push(chars[i..end].iter().collect());
            i = end;
        }
    }
    // Columns left empty at the end (a trailing new line) are dropped.
    while out.last().is_some_and(|c: &String| c.is_empty()) {
        out.pop();
    }
    out
}

/// A run of text on a page (same font, one line) that can be edited as a whole.
#[derive(Clone, Debug)]
pub struct TextItem {
    /// The page objects (as PDFium numbers them) that make up the run.
    pub objects: Vec<ObjPath>,
    pub text: String,
    /// Bounding box as fractions of the displayed page (0..1, origin top-left).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Font name (subset prefix removed).
    pub font: String,
    /// Font size in points as it appears on the page.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: [u8; 3],
    /// Invisible text, e.g. the text layer of an OCRed scan.
    pub invisible: bool,
    /// Right-to-left text.
    pub rtl: bool,
    /// A column of vertical writing (CJK text written down the page): its
    /// text reads top to bottom, and the columns of its paragraph go from
    /// right to left.
    pub vertical: bool,
    /// Index of the paragraph (in [`PageText::paragraphs`]).
    pub paragraph: usize,
    /// Baseline of the first line (fraction of the displayed page height).
    pub baseline: f32,
    /// Letters drawn as vector outlines or scanned, recognised with OCR (see
    /// [`outlined_text`] and [`scanned_text`]).
    pub outlined: bool,
    /// A line of a scan ([`scanned_text`]): its exact box. Edit it with
    /// [`TextEdit::ScanText`].
    pub scan: Option<ScanBox>,
}

/// A paragraph: runs on consecutive lines of one column.
#[derive(Clone, Debug)]
pub struct ParagraphInfo {
    /// Indices into [`PageText::items`].
    pub items: Vec<usize>,
    /// The text, lines joined by spaces (and words split by a hyphen joined again).
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub align: Align,
    pub lines: usize,
    /// On tagged PDFs, the role of the structure element the paragraph is
    /// ("P", "H1", "LI", "TD" …); its lines are grouped by the structure.
    pub role: Option<String>,
}

/// The editable text of a page.
#[derive(Clone, Debug)]
pub struct PageText {
    /// Size of the displayed page in points.
    pub width: f32,
    pub height: f32,
    pub items: Vec<TextItem>,
    pub paragraphs: Vec<ParagraphInfo>,
    /// Shapes on the page that look like letters turned into outlines (not
    /// text): [`outlined_text`] can recognise them.
    pub outlined_shapes: usize,
    pub images: Vec<ImageItem>,
    /// Lines, boxes and other drawn shapes ([`TextEdit::Shape`] changes one).
    pub shapes: Vec<ShapeItem>,
    /// Data tables, with their cells ([`TextEdit::Cell`] edits a cell).
    pub tables: Vec<TableInfo>,
    /// The page is a scan: a picture over most of it, and no text but
    /// invisible text (or less visible text than invisible: lines rewritten
    /// over an OCR layer). [`scanned_text`] recognises its lines.
    pub scanned: bool,
}

/// A picture on a page.
#[derive(Clone, Debug)]
pub struct ImageItem {
    pub path: ObjPath,
    /// Box as fractions of the displayed page (0..1, origin top-left).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A drawn shape on a page (a painted path).
#[derive(Clone, Debug)]
pub struct ShapeItem {
    pub path: ObjPath,
    /// Box as fractions of the displayed page (0..1, origin top-left).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Fill and outline colours (`None`: not filled, no outline).
    pub fill: Option<[u8; 3]>,
    pub stroke: Option<[u8; 3]>,
    /// Outline width in points.
    pub line_width: f32,
}

/// A change to a shape. Colours: `Some(None)` removes the fill or outline.
#[derive(Clone, Debug)]
pub enum ShapeChange {
    Delete,
    /// Moves it by (`dx`, `dy`), fractions of the displayed page.
    Move { dx: f32, dy: f32 },
    Style { fill: Option<Option<[u8; 3]>>, stroke: Option<Option<[u8; 3]>>, line_width: Option<f32> },
}

/// A shape to draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShapeKind {
    #[default]
    Rectangle,
    Ellipse,
    /// From the box's top-left corner to its bottom-right one.
    Line,
    /// A line with a head at the bottom-right end.
    Arrow,
}

/// A change to a picture.
#[derive(Clone, Debug)]
pub enum ImageChange {
    Delete,
    /// Moves and scales the picture into this box (fractions of the displayed page).
    Place { x: f32, y: f32, w: f32, h: f32 },
    /// Shows another picture (PNG, JPEG …) in the same place.
    Replace { file: std::path::PathBuf },
    /// Hides parts of the picture: shares of its shown width and height
    /// cut off at the left, top, right and bottom.
    Crop { left: f32, top: f32, right: f32, bottom: f32 },
    /// Turns the picture a quarter turn clockwise (`quarters` times; negative
    /// for anticlockwise) about its middle.
    Rotate { quarters: i32 },
    /// Mirrors the picture left to right (or top to bottom) in its place.
    Flip { vertical: bool },
    /// Makes the picture see-through (1 opaque, 0 invisible).
    Opacity { value: f32 },
}

/// Style of newly added text.
#[derive(Clone, Debug, Default)]
pub struct NewTextStyle {
    /// Font family; empty for a sans-serif default. "serif" and "mono" pick generic families.
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Width of a text box (fraction of the page width): the text wraps
    /// inside it. `None`: one line per line of the text.
    pub width: Option<f32>,
    /// Alignment of the lines in the box (left by default; justified lines
    /// spread their words, but the last line of a paragraph is flush left).
    pub align: Option<Align>,
    /// Tab stops for tab characters in the text (lines with tabs are not
    /// wrapped). Without stops, tabs go to every half inch.
    pub tabs: Vec<TabStop>,
    /// OpenType features (see [`StyleChange::features`]).
    pub features: String,
    /// Small capitals: lowercase letters drawn as smaller capitals.
    pub small_caps: bool,
}

/// How text after a tab is aligned on its stop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabKind {
    #[default]
    Left,
    Right,
    Center,
    /// The decimal point (or the end of a number without one) on the stop.
    Decimal,
}

/// A tab stop: `pos` points from the left of the text, with an optional
/// leader character filling the gap before the text (".", "-", "_").
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabStop {
    pub pos: f32,
    pub kind: TabKind,
    pub leader: Option<char>,
}

impl TabStop {
    /// Parses stops like "300r." (right-aligned at 300 pt, dot leaders),
    /// "120", "200c", "250d_" separated by commas or spaces: the position in
    /// points, then l/r/c/d for the alignment, then the leader character.
    pub fn parse_list(s: &str) -> Vec<TabStop> {
        let mut out: Vec<TabStop> = s
            .split([',', ' ', ';'])
            .filter_map(|t| {
                let t = t.trim();
                let num: String = t.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
                let num = num.trim_end_matches('.');
                let pos: f32 = num.parse().ok()?;
                let mut rest = t[num.len()..].chars().peekable();
                let kind = match rest.peek().map(|c| c.to_ascii_lowercase()) {
                    Some('r') => TabKind::Right,
                    Some('c') => TabKind::Center,
                    Some('d') => TabKind::Decimal,
                    Some('l') => TabKind::Left,
                    _ => return Some(TabStop { pos, kind: TabKind::Left, leader: rest.next() }),
                };
                rest.next();
                Some(TabStop { pos, kind, leader: rest.next() })
            })
            .collect();
        out.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        out
    }
}

/// Raised or lowered text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Script {
    #[default]
    Normal,
    Super,
    Sub,
}

/// Changes to the look of text (`None` keeps the current value).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleChange {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    /// Font size in points as it appears on the page.
    pub size: Option<f32>,
    pub color: Option<[u8; 3]>,
    /// Another font family (an installed font).
    pub family: Option<String>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub script: Option<Script>,
    /// Space added between letters, in em (0.1 = a tenth of the font size).
    pub letter_spacing: Option<f32>,
    /// Horizontal scale of the letters (1 = unchanged).
    pub scale: Option<f32>,
    /// OpenType features, like "onum tnum -liga ss01 salt=2": a tag turns a
    /// feature on, "-tag" off, "tag=n" picks alternate n. The text is set in
    /// the installed font of its family, which has the features.
    pub features: Option<String>,
    /// Small capitals: lowercase letters drawn as smaller capitals.
    pub small_caps: Option<bool>,
    /// Size relative to the current one (1 = unchanged).
    pub size_scale: Option<f32>,
}

impl StyleChange {
    /// Whether it changes nothing.
    pub fn is_empty(&self) -> bool {
        *self == StyleChange::default()
    }

    /// `other`'s values where it has them, else this one's.
    pub fn merged(&self, other: &StyleChange) -> StyleChange {
        StyleChange {
            bold: other.bold.or(self.bold),
            italic: other.italic.or(self.italic),
            size: other.size.or(self.size),
            color: other.color.or(self.color),
            family: other.family.clone().or_else(|| self.family.clone()),
            underline: other.underline.or(self.underline),
            strike: other.strike.or(self.strike),
            script: other.script.or(self.script),
            letter_spacing: other.letter_spacing.or(self.letter_spacing),
            scale: other.scale.or(self.scale),
            features: other.features.clone().or_else(|| self.features.clone()),
            small_caps: other.small_caps.or(self.small_caps),
            size_scale: match (self.size_scale, other.size_scale) {
                (Some(a), Some(b)) => Some(a * b),
                (a, b) => b.or(a),
            },
        }
    }
}

/// A style change for characters `start..end` of a text (char offsets).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyledSpan {
    pub start: usize,
    pub end: usize,
    pub change: StyleChange,
}

/// Paragraph formatting (`None` keeps what the paragraph has). Lengths are
/// in points of the displayed page; positions are fractions of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParagraphFormat {
    pub align: Option<Align>,
    /// Distance between baselines as a multiple of the font size (1.2 is usual).
    pub line_spacing: Option<f32>,
    /// Left and right edges of the paragraph's box (fractions of the page width).
    pub left: Option<f32>,
    pub right: Option<f32>,
    /// Top of the paragraph's box (fraction of the page height): moves it.
    pub top: Option<f32>,
    /// Indent of the first line (negative: hanging).
    pub first_indent: Option<f32>,
    /// Extra space before and after the paragraph.
    pub space_before: Option<f32>,
    pub space_after: Option<f32>,
    /// A list marker ("•", "1.", "a)") set before the first line, with the
    /// lines indented after it.
    pub list: Option<String>,
    /// Hyphenate words at line ends (default: justified paragraphs only).
    pub hyphenate: Option<bool>,
}

/// One change to a PDF's text. Pages are 0-based; objects are [`TextItem::objects`].
#[derive(Clone, Debug)]
pub enum TextEdit {
    /// Replaces the text of a run. With `fit`, text that would be wider than the
    /// original is condensed to the original width.
    Replace { page: usize, objects: Vec<ObjPath>, text: String, fit: bool },
    /// Removes a run (the space it took stays empty).
    Delete { page: usize, objects: Vec<ObjPath> },
    /// Adds text whose top-left corner is at (`x`, `y`), fractions of the displayed page.
    Insert { page: usize, x: f32, y: f32, text: String, size: f32, color: [u8; 3], style: NewTextStyle },
    /// Changes the style of a run, and its text when `text` is given.
    Restyle { page: usize, objects: Vec<ObjPath>, text: Option<String>, change: StyleChange, fit: bool },
    /// Moves a run by (`dx`, `dy`), fractions of the displayed page.
    Move { page: usize, objects: Vec<ObjPath>, dx: f32, dy: f32 },
    /// Replaces (or with empty `text`, removes) letters drawn as vector
    /// outlines inside the box (`x`, `y`, `w`, `h`, fractions of the displayed
    /// page), writing `text` on `baseline` with an installed font.
    Outlined { page: usize, x: f32, y: f32, w: f32, h: f32, baseline: f32, text: String, size: f32, color: [u8; 3], style: NewTextStyle, fit: bool },
    /// Permanently removes everything in a box (fractions of the displayed
    /// page) — text, shapes, the pixels of pictures, annotations — and fills
    /// it with `fill` (black when `None`).
    Redact { page: usize, x: f32, y: f32, w: f32, h: f32, fill: Option<[u8; 3]> },
    /// Changes a picture ([`PageText::images`]).
    Image { page: usize, path: ObjPath, change: ImageChange },
    /// Adds a picture into a box (fractions of the displayed page).
    InsertImage { page: usize, x: f32, y: f32, w: f32, h: f32, file: std::path::PathBuf },
    /// Sets the text of an annotation ([`annotation_texts`], by its index in
    /// the page's annotations): a free-text annotation's text, or a form
    /// field's value (for check boxes and radio buttons a state, or
    /// "on"/"off"; for choices the shown text or export value). A new
    /// appearance is drawn.
    AnnotationText { page: usize, annot: usize, text: String },
    /// Rewrites a run with text whose parts have a look of their own
    /// (`spans`: char offsets in `text`, changes to the run's look), on the
    /// run's line (unlike [`TextEdit::Paragraph`], nothing is rewrapped).
    StyledRun { page: usize, objects: Vec<ObjPath>, text: String, spans: Vec<StyledSpan>, fit: bool },
    /// Rewrites a paragraph (all its runs) with new text, wrapping it over as
    /// many lines as it needs. With `fit` the text is made smaller instead of
    /// taking more lines; with `push_down` the text below moves down when the
    /// paragraph grows; with `flow` lines that no longer fit in the column
    /// move on to the next column and page (pages are added when needed).
    /// A `\n` in `text` starts a new line. `spans` style parts of the text
    /// (char offsets in `text`); `format` changes the paragraph's layout.
    Paragraph { page: usize, objects: Vec<ObjPath>, text: String, fit: bool, push_down: bool, flow: bool, spans: Vec<StyledSpan>, format: ParagraphFormat },
    /// Rewrites the text of a table cell ([`TableCell`]), wrapping it inside
    /// the cell's box (fractions of the displayed page). With `fit` the text
    /// is made smaller when it would not fit the cell. A `\n` starts a new line.
    Cell { page: usize, x: f32, y: f32, w: f32, h: f32, objects: Vec<ObjPath>, text: String, fit: bool },
    /// Rewrites a line of a scan ([`scanned_text`]; empty `text` removes it):
    /// the ink of its letters is taken out of the picture (the paper stays as
    /// scanned) and `text` is written along its baseline in an installed
    /// font. With `fit`, longer text is condensed to the line's width.
    /// Invisible text over the line (an OCR layer) is removed with it.
    ScanText { page: usize, at: ScanBox, text: String, size: f32, color: [u8; 3], style: NewTextStyle, fit: bool },
    /// Adds invisible text (an OCR text layer, see [`make_searchable`]):
    /// each word stretched to its width, drawn over the page.
    HiddenText { page: usize, words: Vec<HiddenWord> },
    /// New text flowing through linked boxes: it wraps in the first, and
    /// what does not fit goes on in the next (on any page), like threaded
    /// text frames. Text left over after the last box is reported.
    Story { frames: Vec<Frame>, text: String, size: f32, color: [u8; 3], style: NewTextStyle },
    /// Changes a drawn shape ([`PageText::shapes`]).
    Shape { page: usize, path: ObjPath, change: ShapeChange },
    /// Draws a shape in a box (fractions of the displayed page; a line goes
    /// from its top-left to its bottom-right corner, so `w` or `h` can be
    /// negative). `line_width` in points.
    InsertShape { page: usize, kind: ShapeKind, x: f32, y: f32, w: f32, h: f32, fill: Option<[u8; 3]>, stroke: Option<[u8; 3]>, line_width: f32 },
    /// Adds, retargets or removes a link ([`page_links`]).
    Link { page: usize, change: LinkChange },
    /// Adds, answers, marks, recolours or removes a comment ([`page_comments`]).
    Comment { page: usize, change: CommentChange },
    /// Writes a header, footer or watermark ([`page_mark_edits`] makes them
    /// for a whole document): one line of `text`, `margin` points from the
    /// page's edges, turned `angle` degrees anticlockwise, see-through with
    /// `opacity` < 1, behind the page's content or over it.
    Stamp { page: usize, text: String, place: StampPlace, margin: f32, size: f32, color: [u8; 3], style: NewTextStyle, angle: f32, opacity: f32, behind: bool },
}

/// Where a stamp goes on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampPlace {
    Header(Align),
    Footer(Align),
    /// The middle of the page (watermarks).
    Center,
}

/// Headers, footers, page numbers, Bates numbers and a watermark for the
/// pages of a document. Header and footer texts (left, centre, right) can
/// hold `{page}`, `{pages}`, `{bates}`, `{date}` and `{file}`.
#[derive(Clone, Debug, Default)]
pub struct PageMarks {
    pub header: [String; 3],
    pub footer: [String; 3],
    pub size: f32,
    pub color: [u8; 3],
    pub style: NewTextStyle,
    /// Distance from the page's edges, in points.
    pub margin: f32,
    /// Pages to mark (from 0); empty for all.
    pub pages: Vec<usize>,
    /// The number `{page}` shows on the first marked page.
    pub first_number: usize,
    pub bates: Option<Bates>,
    pub watermark: Option<Watermark>,
    /// Replaces `{file}` (the document's name).
    pub file_name: String,
}

/// Bates numbers: `prefix`, the number with at least `digits` digits
/// (counting from `start` on the first marked page), `suffix`.
#[derive(Clone, Debug, Default)]
pub struct Bates {
    pub prefix: String,
    pub suffix: String,
    pub start: u64,
    pub digits: usize,
}

/// Big text across the middle of the page.
#[derive(Clone, Debug)]
pub struct Watermark {
    pub text: String,
    pub size: f32,
    pub color: [u8; 3],
    pub opacity: f32,
    /// Degrees anticlockwise.
    pub angle: f32,
    /// Behind the page's content (else over it).
    pub behind: bool,
}

/// The stamps that put `marks` on a document of `page_count` pages.
pub fn page_mark_edits(page_count: usize, marks: &PageMarks) -> Vec<TextEdit> {
    let pages: Vec<usize> = if marks.pages.is_empty() { (0..page_count).collect() } else { marks.pages.iter().copied().filter(|p| *p < page_count).collect() };
    let date = chrono_free_date();
    let mut out = Vec::new();
    let size = if marks.size > 0.0 { marks.size } else { 10.0 };
    let margin = if marks.margin > 0.0 { marks.margin } else { 28.0 };
    for (k, page) in pages.iter().enumerate() {
        let number = marks.first_number.max(1) + k;
        let bates = marks.bates.as_ref().map(|b| format!("{}{:0width$}{}", b.prefix, b.start + k as u64, b.suffix, width = b.digits)).unwrap_or_default();
        let fill = |t: &str| {
            t.replace("{page}", &number.to_string())
                .replace("{pages}", &(marks.first_number.max(1) + pages.len() - 1).to_string())
                .replace("{bates}", &bates)
                .replace("{date}", &date)
                .replace("{file}", &marks.file_name)
        };
        let aligns = [Align::Left, Align::Center, Align::Right];
        for (texts, header) in [(&marks.header, true), (&marks.footer, false)] {
            for (t, align) in texts.iter().zip(aligns) {
                if t.trim().is_empty() {
                    continue;
                }
                let place = if header { StampPlace::Header(align) } else { StampPlace::Footer(align) };
                out.push(TextEdit::Stamp { page: *page, text: fill(t), place, margin, size, color: marks.color, style: marks.style.clone(), angle: 0.0, opacity: 1.0, behind: false });
            }
        }
        if let Some(w) = marks.watermark.as_ref().filter(|w| !w.text.trim().is_empty()) {
            out.push(TextEdit::Stamp { page: *page, text: fill(&w.text), place: StampPlace::Center, margin, size: w.size, color: w.color, style: marks.style.clone(), angle: w.angle, opacity: w.opacity, behind: w.behind });
        }
    }
    out
}

/// Today's date (year-month-day, UTC), without a date library.
fn chrono_free_date() -> String {
    let secs = crate::unix_now();
    let days = (secs / 86_400) as i64;
    // Days since 1970-01-01 to a civil date (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// A box on a page (fractions of the displayed page) that text flows through.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl TextEdit {
    fn page(&self) -> usize {
        match self {
            TextEdit::Replace { page, .. }
            | TextEdit::Delete { page, .. }
            | TextEdit::Insert { page, .. }
            | TextEdit::Restyle { page, .. }
            | TextEdit::Move { page, .. }
            | TextEdit::Outlined { page, .. }
            | TextEdit::Redact { page, .. }
            | TextEdit::Image { page, .. }
            | TextEdit::InsertImage { page, .. }
            | TextEdit::AnnotationText { page, .. }
            | TextEdit::StyledRun { page, .. }
            | TextEdit::Paragraph { page, .. }
            | TextEdit::Cell { page, .. }
            | TextEdit::Shape { page, .. }
            | TextEdit::InsertShape { page, .. }
            | TextEdit::Link { page, .. }
            | TextEdit::Comment { page, .. }
            | TextEdit::Stamp { page, .. }
            | TextEdit::HiddenText { page, .. }
            | TextEdit::ScanText { page, .. } => *page,
            TextEdit::Story { frames, .. } => frames.first().map(|f| f.page).unwrap_or(0),
        }
    }
}

/// What happened while applying edits.
#[derive(Clone, Debug, Default)]
pub struct EditReport {
    /// Font substitutions and similar remarks, for the user.
    pub notes: Vec<String>,
}

/// How text is searched.
#[derive(Clone, Copy, Debug, Default)]
pub struct FindOptions {
    pub match_case: bool,
    pub whole_word: bool,
    /// The query is a regular expression (Rust `regex` syntax); a
    /// replacement can use its groups as `$1` or `${1}`.
    pub regex: bool,
}

/// An occurrence of searched text (character offsets in the paragraph's text).
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub page: usize,
    pub paragraph: usize,
    pub start: usize,
    pub end: usize,
    /// Some text before and after, for showing the match.
    pub before: String,
    pub found: String,
    pub after: String,
    /// Groups of a regular-expression match (0 = the whole match).
    pub captures: Vec<String>,
}

/// The editable text of a page (0-based).
pub fn page_text(input: &Path, password: Option<&str>, page: usize, pdfium_path: Option<&Path>) -> anyhow::Result<PageText> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let p = document.pages().get(page as PdfPageIndex)?;
    let mut a = analyse(&p)?;
    if document.catalog().is_tagged() {
        // Paragraphs as the document's logical structure has them.
        if let Ok(blocks) = tag_blocks(input, password, &document, page, &a) {
            a.regroup_by_tags(&blocks);
        }
    }
    let mut pt = a.page_text();
    pt.tables = tables::find_tables(&document, &p, page, &a, &pt);
    // A scan whose lines were rewritten (visible text over it now) is
    // marked so by the edit.
    if !pt.scanned && pt.images.iter().any(|i| i.w * i.h > 0.5) {
        pt.scanned = shared_lopdf(input, password, Scope::Document).ok().is_some_and(|d| {
            d.get_pages().get(&(page as u32 + 1)).and_then(|id| d.get_dictionary(*id).ok()).is_some_and(|dict| dict.get(SCAN_MARK).ok().and_then(|o| o.as_bool().ok()) == Some(true))
        });
    }
    Ok(pt)
}

/// A key of the page dictionary set on scans whose lines were rewritten
/// ([`TextEdit::ScanText`]): they stay scans for [`page_text`].
const SCAN_MARK: &[u8] = b"PDF2WordScan";

/// Letters drawn as vector outlines on a page (0-based), recognised with
/// OCR (`language`: Tesseract languages such as "eng+deu", or "auto").
/// Edit them with [`TextEdit::Outlined`].
pub fn outlined_text(input: &Path, password: Option<&str>, page: usize, language: &str, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<TextItem>> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let p = document.pages().get(page as PdfPageIndex)?;
    let a = analyse(&p)?;
    let shapes = a.outline_shapes();
    if shapes.is_empty() {
        return Ok(Vec::new());
    }
    let (pw, ph) = (a.tf.width() as f64, a.tf.height() as f64);
    let img = a.tf.render_with(&p, 300.0 / 72.0, false)?;
    let dpi = img.width() as f32 / pw as f32 * 72.0;
    let installed = crate::scan::available_languages(None);
    let language = match language.trim() {
        "" | "auto" => {
            if installed.is_empty() || installed.iter().any(|l| l == "eng") {
                "eng".to_string()
            } else {
                installed[0].clone()
            }
        }
        l => l.to_string(),
    };
    let settings = crate::ocr::OcrSettings { language, ..Default::default() };
    let mut engine = crate::ocr::OcrEngine::new(settings.clone())?;
    let mut words = engine.recognize(&img, dpi)?;
    // Only words made of outline shapes (not real text, pictures or lines).
    words.retain(|w| {
        let b = &w.bbox;
        let area = (b.width() * b.height()).max(1.0) as f64;
        let covered: f64 = shapes
            .iter()
            .map(|s| {
                let ix = (s.2.min(b.x1 as f64) - s.0.max(b.x0 as f64)).max(0.0);
                let iy = (s.3.min(b.y1 as f64) - s.1.max(b.y0 as f64)).max(0.0);
                ix * iy
            })
            .sum();
        covered / area > 0.25
    });
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let mut raw = crate::model::RawPage { width: pw as f32, height: ph as f32, ..Default::default() };
    crate::ocr::words_to_glyphs(&mut raw, &words, &img, &settings);
    let mut lines: BTreeMap<(u32, u32, u32), Vec<&crate::ocr::OcrWord>> = BTreeMap::new();
    for w in &words {
        lines.entry(w.line_key).or_default().push(w);
    }
    let mut items = Vec::new();
    for ws in lines.values_mut() {
        ws.sort_by(|a, b| a.bbox.x0.total_cmp(&b.bbox.x0));
        let text = ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let mut r = ws[0].bbox;
        for w in ws.iter() {
            r = r.union(&w.bbox);
        }
        let glyph = raw.glyphs.iter().find(|g| r.expand(1.0).contains_point(g.bbox.cx(), g.bbox.cy()));
        let style = glyph.and_then(|g| raw.styles.get(g.style)).cloned().unwrap_or_default();
        let size = if style.size > 0.0 { style.size } else { r.height() * 0.75 };
        let baseline = glyph.map(|g| g.baseline).unwrap_or(r.y1 - 0.2 * size);
        let family = match style.generic {
            crate::model::Generic::Serif => "serif",
            crate::model::Generic::Mono => "monospace",
            _ => "sans-serif",
        };
        items.push(TextItem {
            objects: Vec::new(),
            text,
            x: r.x0 / pw as f32,
            y: r.y0 / ph as f32,
            w: r.width() / pw as f32,
            h: r.height() / ph as f32,
            font: format!("Outlined text ({family})"),
            size,
            bold: style.bold,
            italic: style.italic,
            color: [style.color.0, style.color.1, style.color.2],
            invisible: false,
            rtl: objects::first_strong_rtl(&ws.iter().map(|w| w.text.as_str()).collect::<String>()),
            vertical: false,
            paragraph: usize::MAX,
            baseline: baseline / ph as f32,
            outlined: true,
            scan: None,
        });
    }
    Ok(items)
}

/// The editable text runs of a page (0-based).
pub fn text_items(input: &Path, password: Option<&str>, page: usize, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<TextItem>> {
    Ok(page_text(input, password, page, pdfium_path)?.items)
}

/// Applies `edits` to `input` and writes the result to `output` (a different
/// file) as an incremental update of the original.
pub fn apply_edits(input: &Path, password: Option<&str>, edits: &[TextEdit], output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<EditReport> {
    // Text followed by dot leaders is not condensed to keep its width:
    // the leaders give way instead.
    let mut edits = edits.to_vec();
    let fitted: BTreeSet<usize> = edits.iter().filter(|e| matches!(e, TextEdit::Replace { fit: true, .. } | TextEdit::Restyle { fit: true, .. } | TextEdit::StyledRun { fit: true, .. })).map(TextEdit::page).collect();
    for page in fitted {
        let Ok((objs, _, _)) = object_boxes(input, password, page, pdfium_path) else { continue };
        if !objs.iter().any(|o| is_leader(&o.text)) {
            continue;
        }
        for e in edits.iter_mut().filter(|e| e.page() == page) {
            let (TextEdit::Replace { objects, fit, .. } | TextEdit::Restyle { objects, fit, .. } | TextEdit::StyledRun { objects, fit, .. }) = e else { continue };
            let mine: Vec<&ObjBox> = objs.iter().filter(|o| objects.contains(&o.path)).collect();
            let Some(last) = mine.iter().max_by(|a, b| a.r.total_cmp(&b.r)) else { continue };
            if objs.iter().any(|l| is_leader(&l.text) && !objects.contains(&l.path) && (l.base - last.base).abs() < 0.3 * last.size && l.l >= last.r - 1.0 && l.l - last.r < 3.0 * last.size) {
                *fit = false;
            }
        }
    }
    let edits = edits.as_slice();
    let report = apply_edits_once(input, password, edits, output, pdfium_path)?;
    // Text that got longer runs into dot leaders after it: the leaders
    // give way, redrawn in the room that is left.
    let lines_edited: BTreeSet<usize> = edits
        .iter()
        .filter(|e| matches!(e, TextEdit::Replace { .. } | TextEdit::Restyle { .. } | TextEdit::StyledRun { .. }))
        .map(TextEdit::page)
        .collect();
    let mut fixes = Vec::new();
    for page in lines_edited {
        fixes.extend(leader_fixes(input, output, password, page, pdfium_path).unwrap_or_default());
    }
    if fixes.is_empty() {
        return Ok(report);
    }
    let tmp = output.with_extension("leaders.pdf");
    std::fs::copy(output, &tmp)?;
    let r = apply_edits_once(&tmp, password, &fixes, output, pdfium_path);
    let _ = std::fs::remove_file(&tmp);
    r?;
    Ok(report)
}

/// Lowercase letters with small caps on become capitals drawn smaller.
fn small_caps(chars: &mut [char], changes: &mut [StyleChange]) {
    for (c, ch) in chars.iter_mut().zip(changes.iter_mut()) {
        if ch.small_caps != Some(true) {
            continue;
        }
        ch.small_caps = None;
        let mut up = c.to_uppercase();
        if let (true, Some(u), None) = (c.is_lowercase(), up.next(), up.next()) {
            *c = u;
            ch.size_scale = Some(ch.size_scale.unwrap_or(1.0) * SMALL_CAPS);
        }
    }
}

/// A part of new text: installed font, pieces, advance and size.
type NewPart = (usize, Vec<Piece>, f64, f64);

/// Size of synthetic small capitals relative to capitals.
const SMALL_CAPS: f32 = 0.78;

/// Whether a run is a leader: dots, dashes or rules between an entry and its
/// page number or price.
fn is_leader(text: &str) -> bool {
    let t = text.trim();
    t.chars().filter(|c| matches!(c, '.' | '·' | '…' | '-' | '_')).count() >= 4 && t.chars().all(|c| matches!(c, '.' | '·' | '…' | '-' | '_') || c.is_whitespace())
}

/// A text object's text and box on the displayed page (left, top, right,
/// bottom), its baseline and size.
struct ObjBox {
    path: ObjPath,
    text: String,
    l: f64,
    r: f64,
    base: f64,
    size: f64,
    font: String,
    serif: bool,
    color: [u8; 3],
}

fn object_boxes(input: &Path, password: Option<&str>, page: usize, pdfium_path: Option<&Path>) -> anyhow::Result<(Vec<ObjBox>, f64, f64)> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let doc = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let p = doc.pages().get(page as i32).map_err(|e| anyhow!("page {}: {e}", page + 1))?;
    let a = analyse(&p)?;
    let out = a
        .po
        .objs
        .iter()
        .filter_map(|o| {
            let text: String = o.seq.iter().filter(|(_, g)| !g).map(|(c, _)| *c).collect();
            let (mut l, mut r) = (f64::MAX, f64::MIN);
            for bx in o.boxes.iter().zip(&o.seq).filter(|(_, (_, g))| !g).map(|(b, _)| b) {
                for (x, y) in [(bx[0], bx[1]), (bx[2], bx[3])] {
                    let d = a.tf.point(x as f32, y as f32);
                    l = l.min(d.0 as f64);
                    r = r.max(d.0 as f64);
                }
            }
            let o0 = apply(&o.to_page, o.origin.0, o.origin.1);
            let base = a.tf.point(o0.0 as f32, o0.1 as f32).1 as f64;
            (l < r).then(|| ObjBox { path: o.path.clone(), text, l, r, base, size: o.size as f64, font: o.font.clone(), serif: o.serif, color: o.color })
        })
        .collect();
    Ok((out, a.tf.width() as f64, a.tf.height() as f64))
}

/// Edits that redraw the leaders of `page` that the text before them now
/// overlaps (and did not before), in the room left before their end.
fn leader_fixes(before: &Path, after: &Path, password: Option<&str>, page: usize, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<TextEdit>> {
    // The objects ending in a leader's room on its line.
    let into = |objs: &[ObjBox], l: &ObjBox| -> Option<f64> {
        objs.iter()
            .filter(|p| !is_leader(&p.text) && (p.base - l.base).abs() < 0.3 * l.size && p.l < l.l && p.r > l.l - 0.2 * l.size)
            .map(|p| p.r)
            .reduce(f64::max)
    };
    let (objs, dw, dh) = object_boxes(after, password, page, pdfium_path)?;
    let hit: Vec<(&ObjBox, f64)> = objs.iter().filter(|l| is_leader(&l.text)).filter_map(|l| into(&objs, l).map(|e| (l, e))).collect();
    if hit.is_empty() {
        return Ok(Vec::new());
    }
    let (old, _, _) = object_boxes(before, password, page, pdfium_path)?;
    let mut out = Vec::new();
    for (l, edge) in hit {
        if old.iter().any(|o| o.text == l.text && (o.l - l.l).abs() < 1.0 && (o.base - l.base).abs() < 1.0 && into(&old, o).is_some()) {
            continue;
        }
        let start = edge + 0.3 * l.size;
        // The leader's repeating unit (". " or "."), and its width.
        let t = l.text.trim();
        let unit = if t.contains(' ') { t.split_inclusive(' ').next().unwrap_or(t).to_string() } else { t.chars().next().map(String::from).unwrap_or_default() };
        let units = (t.chars().count() as f64 / unit.chars().count().max(1) as f64).max(1.0);
        let unit_w = (l.r - l.l) / units;
        let n = ((l.r - start) / unit_w * 0.95).floor();
        out.push(TextEdit::Delete { page, objects: vec![l.path.clone()] });
        if n >= 2.0 {
            let serif = l.serif || l.font.to_ascii_lowercase().contains("times");
            out.push(TextEdit::Insert {
                page,
                x: ((l.r - n * unit_w) / dw) as f32,
                y: ((l.base - 0.8 * l.size) / dh) as f32,
                text: unit.repeat(n as usize).trim_end().to_string(),
                size: l.size as f32,
                color: l.color,
                style: NewTextStyle { family: if serif { "serif".into() } else { String::new() }, ..Default::default() },
            });
        }
    }
    Ok(out)
}

fn apply_edits_once(input: &Path, password: Option<&str>, edits: &[TextEdit], output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<EditReport> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let pdoc = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    // Only the pages edited are read (more if text flows on or fonts are learned).
    let mut pages: Vec<usize> = edits.iter().map(|e| e.page()).collect();
    for e in edits {
        if let TextEdit::Story { frames, .. } = e {
            pages.extend(frames.iter().map(|f| f.page));
        }
    }
    pages.sort_unstable();
    pages.dedup();
    let (doc, base) = open_lopdf(input, &bytes, password, &pages, true)?;
    let status = conform::status_of(&doc);
    let mut s = Session::new(&pdoc, doc)?;
    s.base = base;
    s.pdfa1 = status.pdfa.as_deref().is_some_and(|p| p.starts_with("PDF/A-1"));
    // Stories become text in each of their boxes.
    let mut expanded = Vec::new();
    for e in edits {
        if let TextEdit::Story { frames, text, size, color, style } = e {
            expanded.extend(s.story_edits(frames, text, *size, *color, style)?);
        }
    }
    let edits: Vec<&TextEdit> = edits.iter().filter(|e| !matches!(e, TextEdit::Story { .. })).chain(expanded.iter()).collect();
    let mut by_page: BTreeMap<usize, Vec<&TextEdit>> = BTreeMap::new();
    for e in edits {
        if e.page() >= s.page_ids.len() {
            bail!("page {} does not exist", e.page() + 1);
        }
        by_page.entry(e.page()).or_default().push(e);
    }
    // Pages in order; text flowing on from a page is placed on the next one.
    let mut page = by_page.keys().next().copied().unwrap_or(0);
    while page < s.page_ids.len().min(s.pdoc.pages().len() as usize) {
        match by_page.remove(&page) {
            Some(list) => s.edit_page(page, &list).with_context(|| format!("page {}", page + 1))?,
            None if s.carry.is_some() => s.edit_page(page, &[]).with_context(|| format!("page {}", page + 1))?,
            None => match by_page.keys().next() {
                Some(p) => {
                    page = *p;
                    continue;
                }
                None => break,
            },
        }
        page += 1;
    }
    s.flow_new_pages()?;
    let mut notes = s.ctx.notes.clone();
    if !status.signatures.is_empty() {
        notes.push(format!(
            "This PDF is digitally signed ({}): the signatures do not cover the edits, so checking them will report that the document was changed after signing.",
            status.signatures.join(", ")
        ));
    }
    if let Some(p) = &status.pdfa {
        notes.push(format!("The edited PDF keeps {p} conformance: new fonts are embedded, dates and metadata are updated together."));
    }
    let report = EditReport { notes };
    let (mut doc, base) = s.finish()?;
    let (prev, partial) = base.into_document().ok_or_else(|| anyhow!("the file as it was is not kept"))?;
    conform::touch(&mut doc);
    if partial {
        save_appended(bytes, prev, doc, output)?;
    } else {
        save_incremental(bytes, prev, doc, output)?;
    }
    drop(pdoc);
    pdfium.load_pdf_from_file(output, password).map_err(|e| anyhow!("the edited PDF could not be read back ({e})"))?;
    Ok(report)
}

/// Which characters of a text the font of a run can show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlyphCheck {
    /// The run's font.
    pub font: String,
    /// Characters it lacks (they would be set in `substitute`).
    pub missing: Vec<char>,
    /// The installed font chosen for them: the one that looks most like the
    /// run's font (letter widths, weight, x-height, serif or sans).
    pub substitute: Option<String>,
}

/// Checks, before editing, which characters of `text` the font of the run
/// made of `objects` (page 0-based) cannot show, and which installed font
/// would show them.
pub fn check_glyphs(input: &Path, password: Option<&str>, page: usize, objects: &[ObjPath], text: &str, pdfium_path: Option<&Path>) -> anyhow::Result<GlyphCheck> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let pdoc = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let (doc, base) = open_lopdf(input, &bytes, password, &[page], false)?;
    drop(bytes);
    let mut s = Session::new(&pdoc, doc)?;
    s.base = base;
    let ppage = s.pdoc.pages().get(page as PdfPageIndex)?;
    let a = analyse(&ppage)?;
    s.learn_page(page);
    let mut plan = PagePlan { page, page_id: s.page_ids[page], containers: Vec::new() };
    let (c, shows) = s.shows_of(&mut plan, &a, objects)?;
    let sh = plan.containers[c].scan.shows[shows[0]].clone();
    let o = a.po.find(&objects_path(&plan.containers[c], shows[0])).cloned().ok_or_else(|| anyhow!("text object not found"))?;
    let Some(meta) = plan.containers[c].fonts.get(&content::decode_name(&sh.font)).cloned() else {
        return Ok(GlyphCheck { font: fonts::strip_subset(&o.font).to_string(), ..Default::default() });
    };
    if meta.embedded {
        s.learn_for(&meta.key, text);
    }
    let mut missing: Vec<char> = Vec::new();
    for ch in text.chars().filter(|c| !c.is_whitespace()) {
        if !missing.contains(&ch) && encode_in_font(&mut s.ctx, &s.doc, &meta, &ch.to_string()).is_none() {
            missing.push(ch);
        }
    }
    let font = if meta.base.is_empty() { meta.family.clone() } else { meta.base.clone() };
    let substitute = if missing.is_empty() {
        None
    } else {
        let like = fontmatch::sig_of_meta(&mut s.ctx, &s.doc, &meta);
        let ranking = s.ctx.ranking(&like, meta.bold, meta.italic);
        let probe: String = missing.iter().collect();
        fonts::fallback_font(&meta.family, &meta.base, meta.bold, meta.italic, o.serif, o.mono, &probe, Some(ranking.as_slice())).map(|f| f.0)
    };
    Ok(GlyphCheck { font, missing, substitute })
}

/// Rewrites a PDF without the earlier revisions kept by incremental updates
/// (so that removed text is really gone from the file).
pub fn compact(input: &Path, password: Option<&str>, output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<()> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let mut doc = load_lopdf(&bytes, password)?;
    doc.prune_objects();
    doc.save(output).with_context(|| format!("could not write {}", output.display()))?;
    let pdfium = crate::load_pdfium(pdfium_path)?;
    pdfium.load_pdf_from_file(output, password).map_err(|e| anyhow!("the compacted PDF could not be read back ({e})"))?;
    Ok(())
}

/// Finds `query` in the document's paragraphs (also across line breaks).
pub fn find_text(input: &Path, password: Option<&str>, query: &str, opts: FindOptions, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<Match>> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    find_text_with(input, password, query, opts, &StyleFilter::default(), pdfium_path)
}

/// Finds `query` in text that looks like `style` (font, bold, italic, size,
/// colour). With an empty query, finds all text of that look.
pub fn find_text_with(input: &Path, password: Option<&str>, query: &str, opts: FindOptions, style: &StyleFilter, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<Match>> {
    find_text_progress(input, password, query, opts, style, pdfium_path, None, &mut |_, _, _| {})
}

/// Like [`find_text_with`], for long documents: `progress` is told after each
/// page how many pages are done, of how many, and the matches so far; when
/// `cancel` is set the search stops and returns the matches found until then.
#[allow(clippy::too_many_arguments)]
pub fn find_text_progress(
    input: &Path,
    password: Option<&str>,
    query: &str,
    opts: FindOptions,
    style: &StyleFilter,
    pdfium_path: Option<&Path>,
    cancel: Option<&crate::CancelToken>,
    progress: &mut dyn FnMut(usize, usize, &[Match]),
) -> anyhow::Result<Vec<Match>> {
    if query.is_empty() && style.is_empty() {
        return Ok(Vec::new());
    }
    let finder = search::Finder::new(query, opts)?;
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let mut out = Vec::new();
    let total = document.pages().len() as usize;
    for (page, p) in document.pages().iter().enumerate() {
        if page > 0 {
            progress(page, total, &out);
        }
        if cancel.is_some_and(|c| c.is_cancelled()) {
            return Ok(out);
        }
        // The page's plain text first: most pages of a long document are
        // ruled out without analysing them.
        if !p.text().map(|t| finder.may_match(&t.all())).unwrap_or(true) {
            continue;
        }
        let a = analyse(&p)?;
        for (pi, para) in a.paras.iter().enumerate() {
            let styles = (!style.is_empty()).then(|| search::char_styles(&a, &para.src, style));
            let found: Vec<(usize, usize, Vec<String>)> = match (&finder, &styles) {
                (search::Finder::Style, Some(st)) => search::style_spans(&para.text, st).into_iter().map(|(s, e)| (s, e, Vec::new())).collect(),
                (_, Some(st)) => finder
                    .find(&para.text)
                    .into_iter()
                    .filter(|(s, e, _)| st[*s..(*e).min(st.len())].iter().all(|x| *x != Some(false)) && st[*s..(*e).min(st.len())].contains(&Some(true)))
                    .collect(),
                (_, None) => finder.find(&para.text),
            };
            let chars: Vec<char> = para.text.chars().collect();
            for (start, end, captures) in found {
                let b = start.saturating_sub(30);
                let e = (end + 30).min(chars.len());
                out.push(Match {
                    page,
                    paragraph: pi,
                    start,
                    end,
                    before: chars[b..start].iter().collect(),
                    found: chars[start..end].iter().collect(),
                    after: chars[end..e].iter().collect(),
                    captures,
                });
            }
        }
    }
    progress(total, total, &out);
    Ok(out)
}

/// Replaces the given matches (from [`find_text`] on the same file) with
/// `replacement` (with `$1` for groups of a regular-expression match).
pub fn replace_matches(
    input: &Path,
    password: Option<&str>,
    matches: &[Match],
    replacement: &str,
    output: &Path,
    pdfium_path: Option<&Path>,
) -> anyhow::Result<EditReport> {
    replace_matches_styled(input, password, matches, replacement, &StyleChange::default(), output, pdfium_path)
}

/// Like [`replace_matches`], giving the replacement text a look of its own
/// (`change`: bold, colour, size … relative to the text it replaces).
pub fn replace_matches_styled(
    input: &Path,
    password: Option<&str>,
    matches: &[Match],
    replacement: &str,
    change: &StyleChange,
    output: &Path,
    pdfium_path: Option<&Path>,
) -> anyhow::Result<EditReport> {
    let edits = match_edits(input, password, matches, replacement, change, pdfium_path)?;
    if edits.is_empty() {
        std::fs::copy(input, output)?;
        return Ok(EditReport::default());
    }
    apply_edits(input, password, &edits, output, pdfium_path)
}

/// The edits [`replace_matches_styled`] makes: one per run that holds a
/// match (useful to check them with [`check_edits`] afterwards).
pub fn match_edits(input: &Path, password: Option<&str>, matches: &[Match], replacement: &str, change: &StyleChange, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<TextEdit>> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let mut edits = Vec::new();
    let mut pages: BTreeMap<usize, Vec<&Match>> = BTreeMap::new();
    for m in matches {
        pages.entry(m.page).or_default().push(m);
    }
    for (page, ms) in pages {
        let p = document.pages().get(page as PdfPageIndex)?;
        let a = analyse(&p)?;
        // Matches in the OCR layer of a scan: the words are rewritten in the
        // picture (changing the invisible text alone would show nothing).
        if a.page_text().scanned {
            let wanted: Vec<(String, String)> = ms.iter().map(|m| (m.found.clone(), search::expand(replacement, &m.captures))).collect();
            edits.extend(scans::scan_match_edits(input, password, page, &wanted, pdfium_path)?);
            continue;
        }
        // Per run: characters removed, and text inserted before a character.
        let mut removed: HashMap<usize, HashSet<usize>> = HashMap::new();
        let mut inserted: HashMap<usize, BTreeMap<usize, String>> = HashMap::new();
        for m in ms {
            let Some(para) = a.paras.get(m.paragraph) else { continue };
            let mut first = true;
            for pos in m.start..m.end.min(para.src.len()) {
                if let Src::Run(r, i) = para.src[pos] {
                    removed.entry(r).or_default().insert(i);
                    if first {
                        inserted.entry(r).or_default().insert(i, search::expand(replacement, &m.captures));
                        first = false;
                    }
                }
            }
            for &(pos, r, i) in &para.hyphens {
                if pos > m.start && pos < m.end {
                    removed.entry(r).or_default().insert(i);
                }
            }
        }
        let mut runs: Vec<usize> = removed.keys().copied().collect();
        runs.sort_unstable();
        for r in runs {
            let mut text = String::new();
            let mut spans = Vec::new();
            let mut len = 0;
            for (i, c) in a.texts[r].chars().enumerate() {
                if let Some(s) = inserted.get(&r).and_then(|m| m.get(&i)) {
                    text.push_str(s);
                    let n = s.chars().count();
                    if n > 0 && !change.is_empty() {
                        spans.push(StyledSpan { start: len, end: len + n, change: change.clone() });
                    }
                    len += n;
                }
                if !removed[&r].contains(&i) {
                    text.push(c);
                    len += 1;
                }
            }
            let objects = a.run_paths(r);
            let fit = inserted.contains_key(&r);
            edits.push(if text.trim().is_empty() {
                TextEdit::Delete { page, objects }
            } else if spans.is_empty() {
                TextEdit::Replace { page, objects, text, fit }
            } else {
                TextEdit::StyledRun { page, objects, text, spans, fit }
            });
        }
    }
    drop(document);
    Ok(edits)
}

/// Replaces every occurrence of `find`. Returns the number of occurrences replaced.
pub fn find_replace(
    input: &Path,
    password: Option<&str>,
    find: &str,
    replace: &str,
    opts: FindOptions,
    output: &Path,
    pdfium_path: Option<&Path>,
) -> anyhow::Result<(usize, EditReport)> {
    if find.is_empty() {
        bail!("nothing to find");
    }
    let matches = find_text(input, password, find, opts, pdfium_path)?;
    if matches.is_empty() {
        return Ok((0, EditReport::default()));
    }
    let report = replace_matches(input, password, &matches, replace, output, pdfium_path)?;
    Ok((matches.len(), report))
}

/// Redacts the given matches (from [`find_text`] on the same file): their
/// characters are removed for good and covered with `fill` (black when `None`).
pub fn redact_matches(input: &Path, password: Option<&str>, matches: &[Match], fill: Option<[u8; 3]>, output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<EditReport> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let mut edits = Vec::new();
    let mut pages: BTreeMap<usize, Vec<&Match>> = BTreeMap::new();
    for m in matches {
        pages.entry(m.page).or_default().push(m);
    }
    for (page, ms) in pages {
        let p = document.pages().get(page as PdfPageIndex)?;
        let a = analyse(&p)?;
        let (pw, ph) = (a.tf.width() as f64, a.tf.height() as f64);
        for m in ms {
            let Some(para) = a.paras.get(m.paragraph) else { continue };
            // Character boxes of the match, one box per text object.
            let mut boxes: BTreeMap<usize, [f64; 4]> = BTreeMap::new();
            for pos in m.start..m.end.min(para.src.len()) {
                let Src::Run(r, i) = para.src[pos] else { continue };
                let Some((k, ci)) = objects::run_char_map(&a.po.objs, &a.runs[r]).get(i).copied().flatten() else { continue };
                let b = a.po.objs[k].boxes[ci];
                let e = boxes.entry(k).or_insert(b);
                *e = [e[0].min(b[0]), e[1].min(b[1]), e[2].max(b[2]), e[3].max(b[3])];
            }
            for b in boxes.values() {
                let r = disp_rect(&a.tf, *b);
                let pad = 0.5;
                edits.push(TextEdit::Redact {
                    page,
                    x: ((r.0 - pad) / pw) as f32,
                    y: ((r.1 - pad) / ph) as f32,
                    w: ((r.2 - r.0 + 2.0 * pad) / pw) as f32,
                    h: ((r.3 - r.1 + 2.0 * pad) / ph) as f32,
                    fill,
                });
            }
        }
    }
    drop(document);
    if edits.is_empty() {
        std::fs::copy(input, output)?;
        return Ok(EditReport::default());
    }
    apply_edits(input, password, &edits, output, pdfium_path)
}

/// Width and height in pixels of a picture file, if it can be read.
pub fn image_size(file: &Path) -> Option<(u32, u32)> {
    image::image_dimensions(file).ok()
}

/// A page-space rectangle (left, bottom, right, top) on the display (left, top, right, bottom).
fn disp_rect(tf: &PageTransform, r: [f64; 4]) -> (f64, f64, f64, f64) {
    let p = tf.point(r[0] as f32, r[1] as f32);
    let q = tf.point(r[2] as f32, r[3] as f32);
    (p.0.min(q.0) as f64, p.1.min(q.1) as f64, p.0.max(q.0) as f64, p.1.max(q.1) as f64)
}

/// A box in fractions of the display (x, y, w, h) in page space (left, bottom, right, top).
fn display_box_to_page(tf: &PageTransform, b: [f32; 4]) -> [f64; 4] {
    let (dw, dh) = (tf.width(), tf.height());
    let corners = [(b[0], b[1]), (b[0] + b[2], b[1]), (b[0] + b[2], b[1] + b[3]), (b[0], b[1] + b[3])].map(|(x, y)| tf.to_user(x * dw, y * dh));
    let xs = corners.iter().map(|c| c.0 as f64);
    let ys = corners.iter().map(|c| c.1 as f64);
    [xs.clone().fold(f64::MAX, f64::min), ys.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max), ys.fold(f64::MIN, f64::max)]
}

/// Share of `b`'s area inside `r` (both left, bottom, right, top).
fn inside_share(b: [f64; 4], r: [f64; 4]) -> f64 {
    let area = ((b[2] - b[0]) * (b[3] - b[1])).max(1e-9);
    let ix = (b[2].min(r[2]) - b[0].max(r[0])).max(0.0);
    let iy = (b[3].min(r[3]) - b[1].max(r[1])).max(0.0);
    if b[2] - b[0] < 1e-6 || b[3] - b[1] < 1e-6 {
        // A degenerate box (a line): inside when its centre is.
        let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        return if cx >= r[0] && cx <= r[2] && cy >= r[1] && cy <= r[3] { 1.0 } else { 0.0 };
    }
    ix * iy / area
}

fn find_in(text: &str, query: &str, opts: FindOptions) -> Vec<(usize, usize)> {
    let fold = |c: char| if opts.match_case { c } else { c.to_lowercase().next().unwrap_or(c) };
    let t: Vec<char> = text.chars().collect();
    let q: Vec<char> = query.chars().map(fold).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + q.len() <= t.len() {
        if t[i..i + q.len()].iter().zip(&q).all(|(a, b)| fold(*a) == *b) {
            let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
            let ok = !opts.whole_word || (!word(i.checked_sub(1).and_then(|k| t.get(k))) && !word(t.get(i + q.len())));
            if ok {
                out.push((i, i + q.len()));
                i += q.len().max(1);
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The last file parsed by [`shared_lopdf`], with what identifies its
/// contents.
struct ParsedFile {
    path: PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    password: Option<String>,
    doc: std::sync::Arc<lopdf::Document>,
}

static PARSED: std::sync::Mutex<Option<ParsedFile>> = std::sync::Mutex::new(None);

/// What a reading-only call needs of a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The catalog, the page tree and the page dictionaries.
    Document,
    /// That and one page (0-based) with everything it uses.
    Page(usize),
    /// Every object.
    All,
}

/// Documents read in part lately (the same page is asked for several times
/// when it is shown).
static PARTS: std::sync::Mutex<Vec<PartRead>> = std::sync::Mutex::new(Vec::new());

/// A document read in part: of which file, how far, and the objects.
type PartRead = (std::sync::Arc<lazy::Index>, Scope, std::sync::Arc<lopdf::Document>);

/// The file parsed for reading only, as far as `scope` needs: a page of a
/// long document is read with what it uses, not the whole file. Kept for the
/// next call while the file is unchanged.
pub(crate) fn shared_lopdf(input: &Path, password: Option<&str>, scope: Scope) -> anyhow::Result<std::sync::Arc<lopdf::Document>> {
    if scope != Scope::All {
        if let Some(index) = lazy::index(input, password) {
            let mut parts = PARTS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, _, d)) = parts.iter().find(|(i, s, _)| std::sync::Arc::ptr_eq(i, &index) && *s == scope) {
                return Ok(d.clone());
            }
            let pages: Vec<usize> = match scope {
                Scope::Page(p) => vec![p],
                _ => Vec::new(),
            };
            if let Some(partial) = lazy::Partial::open(index.clone(), &pages) {
                let doc = std::sync::Arc::new(partial.base);
                parts.retain(|(i, _, _)| std::sync::Arc::ptr_eq(i, &index));
                if parts.len() >= 4 {
                    parts.remove(0);
                }
                parts.push((index, scope, doc.clone()));
                return Ok(doc);
            }
        }
    }
    shared_whole(input, password)
}

/// The whole file parsed for reading only, kept for the next call while the
/// file is unchanged.
fn shared_whole(input: &Path, password: Option<&str>) -> anyhow::Result<std::sync::Arc<lopdf::Document>> {
    let meta = std::fs::metadata(input).with_context(|| format!("could not read {}", input.display()))?;
    let path = input.canonicalize().unwrap_or_else(|_| input.to_path_buf());
    let (len, modified) = (meta.len(), meta.modified().ok());
    let password = password.filter(|p| !p.is_empty()).map(str::to_string);
    let same = |c: &ParsedFile| c.path == path && c.len == len && c.modified == modified && c.password == password && modified.is_some();
    if let Some(c) = PARSED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|c| same(c)) {
        return Ok(c.doc.clone());
    }
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = std::sync::Arc::new(load_lopdf(&bytes, password.as_deref())?);
    // Changed while it was read: not kept.
    if std::fs::metadata(input).ok().and_then(|m| m.modified().ok()) == modified && bytes.len() as u64 == len {
        *PARSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(ParsedFile { path, len, modified, password, doc: doc.clone() });
    }
    Ok(doc)
}

pub(crate) fn load_lopdf(bytes: &[u8], password: Option<&str>) -> anyhow::Result<lopdf::Document> {
    let opts = match password {
        Some(pw) if !pw.is_empty() => lopdf::LoadOptions::with_password(pw),
        _ => lopdf::LoadOptions::default(),
    };
    lopdf::Document::load_mem_with_options(bytes, opts).map_err(|e| anyhow!("this PDF cannot be edited ({e})"))
}

/// Writes `doc` as an incremental update of `prev` (the original file
/// `bytes`): only new and changed objects are appended.
pub(crate) fn save_incremental(bytes: Vec<u8>, prev: lopdf::Document, mut doc: lopdf::Document, output: &Path) -> anyhow::Result<()> {
    let changed: Vec<(ObjectId, Object)> = doc
        .objects
        .iter()
        .filter(|(id, o)| prev.objects.get(id) != Some(o))
        .map(|(id, o)| (*id, o.clone()))
        .collect();
    let max_id = doc.max_id;
    // The document information (made new, e.g. by setting a title on a file
    // that had none) is a trailer entry: the update's trailer starts as the
    // old one.
    let info = doc.trailer.get(b"Info").ok().filter(|i| prev.trailer.get(b"Info").ok() != Some(*i)).cloned();
    let mut inc = lopdf::IncrementalDocument::create_from(bytes, prev);
    for (id, o) in changed {
        inc.new_document.set_object(id, o);
    }
    if let Some(info) = info {
        inc.new_document.trailer.set("Info", info);
    }
    inc.new_document.max_id = inc.new_document.max_id.max(max_id);
    if inc.save(output).is_ok() {
        return Ok(());
    }
    // Some files (e.g. still encrypted ones) cannot be updated incrementally.
    doc.save(output).with_context(|| format!("could not write {}", output.display()))?;
    Ok(())
}

/// Like [`save_incremental`] for a document read in part (`prev`: the
/// objects read, as they were): it can only be saved as an update.
fn save_appended(bytes: Vec<u8>, prev: lopdf::Document, doc: lopdf::Document, output: &Path) -> anyhow::Result<()> {
    let changed: Vec<(ObjectId, Object)> = doc.objects.iter().filter(|(id, o)| prev.objects.get(id) != Some(o)).map(|(id, o)| (*id, o.clone())).collect();
    let info = doc.trailer.get(b"Info").ok().filter(|i| prev.trailer.get(b"Info").ok() != Some(*i)).cloned();
    let mut inc = lopdf::IncrementalDocument::create_from(bytes, prev);
    for (id, o) in changed {
        inc.new_document.set_object(id, o);
    }
    if let Some(info) = info {
        inc.new_document.trailer.set("Info", info);
    }
    inc.new_document.max_id = inc.new_document.max_id.max(doc.max_id);
    inc.save(output).with_context(|| format!("could not write {}", output.display()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Page analysis
// ---------------------------------------------------------------------------

struct Analysis {
    po: PageObjects,
    /// Runs: indices into `po.objs`.
    runs: Vec<Vec<usize>>,
    texts: Vec<String>,
    geoms: Vec<RunGeom>,
    lines: Vec<Line>,
    paras: Vec<Para>,
    tf: PageTransform,
}

fn analyse(page: &PdfPage) -> anyhow::Result<Analysis> {
    let po = page_objects(page)?;
    let tf = PageTransform::new(page);
    let runs = group_runs(&po.objs);
    let texts: Vec<String> = runs.iter().map(|g| run_text(&po.objs, g)).collect();
    let geoms: Vec<RunGeom> = runs.iter().map(|g| run_geom(&po.objs, g, &tf)).collect();
    let containers: Vec<Vec<usize>> = runs.iter().map(|g| po.objs[g[0]].container().to_vec()).collect();
    let lines = group_lines(&texts, &geoms, &containers);
    let paras = group_paragraphs(&lines, &geoms, &containers, &texts);
    Ok(Analysis { po, runs, texts, geoms, lines, paras, tf })
}

/// The block-level structure element (and role) of each run of a page of
/// a tagged PDF.
fn tag_blocks(input: &Path, password: Option<&str>, pdoc: &PdfDocument, page: usize, a: &Analysis) -> anyhow::Result<Vec<Option<(ObjectId, String)>>> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let (doc, base) = open_lopdf(input, &bytes, password, &[page], false)?;
    drop(bytes);
    let mut s = Session::new(pdoc, doc)?;
    s.base = base;
    let mut plan = PagePlan { page, page_id: s.page_ids[page], containers: Vec::new() };
    let c = s.container(&mut plan, &a.po, &[])?;
    let cp = &plan.containers[c];
    let blocks = tags::page_blocks(&s.doc, plan.page_id);
    Ok(a
        .runs
        .iter()
        .map(|g| {
            let o = &a.po.objs[g[0]];
            // Content of the page itself (forms have their own ids).
            let [k] = o.path.as_slice() else { return None };
            let sh = &cp.scan.shows[cp.show_of(*k)?];
            let mcid = sh.marked.iter().rev().find_map(|m| m.mcid)?;
            blocks.get(&mcid).cloned()
        })
        .collect())
}

impl Analysis {
    /// Groups lines into paragraphs by the blocks of the logical structure
    /// (`blocks`: of each run).
    fn regroup_by_tags(&mut self, blocks: &[Option<(ObjectId, String)>]) {
        if blocks.iter().all(Option::is_none) {
            return;
        }
        let of_line: Vec<Option<(u64, String)>> = self
            .lines
            .iter()
            .map(|l| l.runs.iter().find_map(|r| blocks.get(*r).cloned().flatten()).map(|(id, role)| (((id.0 as u64) << 16) | id.1 as u64, role)))
            .collect();
        let containers: Vec<Vec<usize>> = self.runs.iter().map(|g| self.po.objs[g[0]].container().to_vec()).collect();
        self.paras = objects::regroup_by_blocks(&self.paras, &self.lines, &self.geoms, &containers, &self.texts, &of_line);
    }

    /// The paragraph made of the lines that hold `objects`: a paragraph as
    /// found on the page, or several joined, or some lines of one split off.
    fn para_of_objects(&self, objects: &[ObjPath]) -> anyhow::Result<Para> {
        let runs: HashSet<usize> = objects.iter().filter_map(|o| self.run_of(o)).collect();
        if runs.is_empty() {
            bail!("text run not found");
        }
        let lines: Vec<usize> = (0..self.lines.len()).filter(|l| self.lines[*l].runs.iter().any(|r| runs.contains(r))).collect();
        if let Some(p) = self.paras.iter().find(|p| p.lines == lines) {
            return Ok(p.clone());
        }
        let containers: Vec<Vec<usize>> = self.runs.iter().map(|g| self.po.objs[g[0]].container().to_vec()).collect();
        if lines.iter().any(|l| containers[self.lines[*l].runs[0]] != containers[self.lines[lines[0]].runs[0]]) {
            bail!("the lines to join are not in the same text container");
        }
        Ok(objects::make_para(&self.lines, lines, &self.geoms, &self.texts))
    }

    fn run_paths(&self, r: usize) -> Vec<ObjPath> {
        self.runs[r].iter().map(|k| self.po.objs[*k].path.clone()).collect()
    }

    fn run_of(&self, path: &[usize]) -> Option<usize> {
        self.runs.iter().position(|g| g.iter().any(|k| self.po.objs[*k].path == path))
    }

    fn para_of_run(&self, r: usize) -> Option<usize> {
        let line = self.lines.iter().position(|l| l.runs.contains(&r))?;
        self.paras.iter().position(|p| p.lines.contains(&line))
    }

    fn page_text(&self) -> PageText {
        let (pw, ph) = (self.tf.width().max(1.0) as f64, self.tf.height().max(1.0) as f64);
        let mut items = Vec::new();
        let mut item_of_run = vec![None; self.runs.len()];
        for (r, g) in self.runs.iter().enumerate() {
            let text = &self.texts[r];
            if text.trim().is_empty() {
                continue;
            }
            let first = &self.po.objs[g[0]];
            let geo = &self.geoms[r];
            let base = fonts::strip_subset(&first.font).to_string();
            item_of_run[r] = Some(items.len());
            items.push(TextItem {
                objects: self.run_paths(r),
                text: text.clone(),
                x: (geo.left / pw) as f32,
                y: (geo.top / ph) as f32,
                w: ((geo.right - geo.left) / pw) as f32,
                h: ((geo.bottom - geo.top) / ph) as f32,
                font: if base.is_empty() { crate::fonts::analyse_font_name(&first.font).family } else { base },
                size: first.size,
                bold: first.bold_flag || first.fill_stroke,
                italic: first.italic_flag || first.skewed(),
                color: first.color,
                invisible: first.invisible,
                rtl: text.chars().find(|c| c.is_alphabetic()).is_some_and(is_rtl),
                vertical: geo.vertical,
                paragraph: self.para_of_run(r).unwrap_or(0),
                baseline: (geo.baseline / ph) as f32,
                outlined: false,
                scan: None,
            });
        }
        let paragraphs = self
            .paras
            .iter()
            .map(|p| ParagraphInfo {
                items: p.lines.iter().flat_map(|l| self.lines[*l].runs.iter().filter_map(|r| item_of_run[*r])).collect(),
                text: p.text.clone(),
                x: (p.left / pw) as f32,
                y: (p.top / ph) as f32,
                w: ((p.right - p.left) / pw) as f32,
                h: ((p.bottom - p.top) / ph) as f32,
                align: p.align,
                lines: p.lines.len(),
                role: p.role.clone(),
            })
            .collect();
        let images: Vec<ImageItem> = self
            .po
            .images
            .iter()
            .map(|im| {
                let r = disp_rect(&self.tf, im.rect);
                ImageItem { path: im.path.clone(), x: (r.0 / pw) as f32, y: (r.1 / ph) as f32, w: ((r.2 - r.0) / pw) as f32, h: ((r.3 - r.1) / ph) as f32 }
            })
            .collect();
        let shapes = self
            .po
            .shapes
            .iter()
            .map(|sh| {
                let r = disp_rect(&self.tf, sh.rect);
                ShapeItem { path: sh.path.clone(), x: (r.0 / pw) as f32, y: (r.1 / ph) as f32, w: ((r.2 - r.0) / pw) as f32, h: ((r.3 - r.1) / ph) as f32, fill: sh.fill, stroke: sh.stroke, line_width: sh.width }
            })
            .collect();
        // A picture over most of the page and no more visible text than an
        // OCR layer's (lines of a scan already rewritten are visible).
        let chars = |inv: bool| items.iter().filter(|i| i.invisible == inv).map(|i| i.text.chars().count()).sum::<usize>();
        let scanned = chars(false) <= chars(true) && images.iter().any(|i| i.w * i.h > 0.5);
        PageText { width: pw as f32, height: ph as f32, items, paragraphs, outlined_shapes: self.outline_shapes().len(), images, shapes, tables: Vec::new(), scanned }
    }

    /// Letter-like outline shapes away from real text (display points: left, top, right, bottom).
    fn outline_shapes(&self) -> Vec<(f64, f64, f64, f64)> {
        self.po
            .glyph_paths
            .iter()
            .map(|r| {
                let p = self.tf.point(r[0] as f32, r[1] as f32);
                let q = self.tf.point(r[2] as f32, r[3] as f32);
                (p.0.min(q.0) as f64, p.1.min(q.1) as f64, p.0.max(q.0) as f64, p.1.max(q.1) as f64)
            })
            .filter(|s| !self.geoms.iter().any(|g| s.0 < g.right && s.2 > g.left && s.1 < g.bottom && s.3 > g.top))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Planned output
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum RunFont {
    /// A font resource of the content stream (name as written).
    Res(Vec<u8>),
    /// An installed font (index into the session's fallbacks).
    Fallback(usize),
    /// A font object (added to the resources when needed).
    Obj(ObjectId),
}

#[derive(Clone, Debug)]
enum Item {
    Tok(Tok),
    Piece(Piece),
}

#[derive(Clone, Debug, Default)]
struct SegRun {
    /// `None`: the font of the operator being replaced.
    font: Option<RunFont>,
    size: f64,
    color: Option<[u8; 3]>,
    /// Synthetic bold: stroke width (user space).
    stroke: Option<f64>,
    /// Text render mode to set (e.g. 0 to undo a synthetic bold).
    render: Option<i32>,
    /// Horizontal scaling (fraction).
    tz: Option<f64>,
    /// Character and word spacing.
    tc: Option<f64>,
    tw: Option<f64>,
    /// Text matrix for this run (else it follows the previous run).
    tm: Option<Mat>,
    items: Vec<Item>,
    base_rise: f64,
    /// Underlines and strike-through lines, in the run's text space.
    deco: Vec<Deco>,
}

/// A line drawn with text (underline, strike-through): from `x0` to `x1` at
/// height `y` (the run's text space, before its matrix), `thick` thick.
#[derive(Clone, Debug)]
struct Deco {
    x0: f64,
    x1: f64,
    y: f64,
    thick: f64,
    color: [u8; 3],
}

/// How a paragraph is laid out again.
#[derive(Clone, Debug, Default)]
struct Wrap {
    /// Make the text smaller (down to 70 %, or 60 % in a frame) rather than use more lines.
    fit: bool,
    /// Move the text below down when the paragraph grows.
    push_down: bool,
    /// Move what no longer fits in the column on to the next column and page.
    flow: bool,
    /// A box to wrap in (display points: left, top, right, bottom), such as a table cell.
    frame: Option<[f64; 4]>,
    /// Styles of parts of the new text.
    spans: Vec<StyledSpan>,
    format: ParagraphFormat,
}

/// A paragraph laid out again.
struct Wrapped {
    c: usize,
    shows: Vec<usize>,
    anchor: Show,
    /// The anchor's text space → container space.
    ma: Mat,
    /// Container space → page space.
    to_page: Mat,
    /// The runs of each new line (text matrices in the anchor's text space).
    lines: Vec<Vec<SegRun>>,
    /// Baseline step (anchor text space).
    pitch: f64,
    old_lines: usize,
    /// The paragraph's runs.
    runs: Vec<usize>,
    /// More lines than the frame holds.
    overfull: bool,
    /// How much taller the paragraph got (anchor text space, downwards).
    grown: f64,
}

#[derive(Clone, Debug)]
struct Segment {
    /// Operators kept from a `"` operator (state it sets).
    prefix: String,
    /// Reset character spacing, word spacing, scaling and rise first.
    reset: bool,
    runs: Vec<SegRun>,
    /// Back to the text position the replaced operator left (see [`resume`]).
    resume: String,
    /// The same glyphs, only moved (their text is unchanged).
    moved: bool,
}

#[derive(Clone, Debug)]
enum Part {
    Raw(String),
    Tf(RunFont, f64),
    Tj(Vec<Item>, f64, f64),
}

#[derive(Clone, Debug)]
enum Out {
    Parts(Vec<Part>),
    /// Drawn in its own text object where the replaced operator was.
    Seg(Segment),
    /// Drawn at the end of the content, in the page's own coordinates.
    Block(Segment),
}

/// One content stream being edited: the page's, or a form XObject's.
struct CPlan {
    path: ObjPath,
    content: Vec<u8>,
    scan: Scan,
    scan_error: Option<String>,
    fonts: HashMap<Vec<u8>, FontMeta>,
    /// The form XObject (for forms) and its rank among its parent's forms.
    xobject: Option<ObjectId>,
    rank: usize,
    /// The form's matrix: the coordinate space its content starts in.
    matrix: Mat,
    resources: Dictionary,
    res_dirty: bool,
    splices: Vec<(usize, usize, Out)>,
    appended: Vec<Out>,
    /// Headers, footers and watermarks: (behind the page's content, graphics
    /// state set first, the text). Drawn as pagination artifacts.
    stamps: Vec<(bool, String, Out)>,
    /// Tagged PDF: the page's content belongs to the logical structure.
    tagged: bool,
    /// Next free marked-content id; ids given to pieces of split sequences
    /// (original, new); ids of new content.
    next_mcid: i64,
    splits: Vec<(i64, i64)>,
    fresh: Vec<i64>,
}

impl CPlan {
    fn show_of(&self, index: usize) -> Option<usize> {
        self.scan.shows.iter().position(|s| s.object == index)
    }

    fn check(&self) -> anyhow::Result<()> {
        match &self.scan_error {
            Some(e) => bail!("the text cannot be edited here: {e}"),
            None => Ok(()),
        }
    }

    /// Resource name for object `id` in `category` ("Font", "XObject").
    fn resource_name(&mut self, doc: &lopdf::Document, category: &[u8], id: ObjectId) -> Vec<u8> {
        let mut sub = self.resources.get(category).ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()).cloned().unwrap_or_default();
        if let Some((name, _)) = sub.iter().find(|(_, v)| matches!(v, Object::Reference(r) if *r == id)) {
            return name.clone();
        }
        let prefix = if category == b"Font" { "P2WF" } else { "P2WX" };
        let name = (1..).map(|i| format!("{prefix}{i}").into_bytes()).find(|n| !sub.has(n)).unwrap_or_default();
        sub.set(name.clone(), id);
        self.resources.set(category.to_vec(), sub);
        self.res_dirty = true;
        name
    }
}

struct PagePlan {
    page: usize,
    page_id: ObjectId,
    containers: Vec<CPlan>,
}

struct Session<'a, 'b> {
    pdoc: &'a PdfDocument<'b>,
    doc: lopdf::Document,
    page_ids: Vec<ObjectId>,
    ctx: Ctx,
    plans: Vec<PagePlan>,
    /// Content streams built now are learned from.
    learning: bool,
    /// Lines that flow on to the next page.
    carry: Option<flow::Carry>,
    /// PDF/A-1 (no transparency: pictures are flattened).
    pdfa1: bool,
    /// Annotation appearances to draw once fonts are embedded.
    pending_aps: Vec<annots::PendingAp>,
    /// Changes to the scanned pictures under edited scan lines.
    erase: Vec<ScanOp>,
    /// The file's objects as they were, where pages are read on demand.
    base: Base,
    /// The fonts of pages `learn_for` looked at (so they are read once).
    page_fonts: HashMap<usize, HashSet<fonts::FontKey>>,
}

/// The objects of the file being edited as they were before the edit.
enum Base {
    /// Not kept (nothing is saved).
    None,
    /// The whole file.
    Whole(Box<lopdf::Document>),
    /// What has been read of it: more pages are read when they are reached.
    Partial(Box<lazy::Partial>),
}

impl Base {
    /// The objects as they were (for an incremental save), and whether that is only part of the file.
    fn into_document(self) -> Option<(lopdf::Document, bool)> {
        match self {
            Base::None => None,
            Base::Whole(d) => Some((*d, false)),
            Base::Partial(p) => Some((p.base, true)),
        }
    }
}

/// The document to edit pages `pages` (0-based) of, and the objects as they
/// were: read on demand where the file allows it, whole otherwise (`keep`:
/// whether a whole copy is kept for saving).
fn open_lopdf(input: &Path, bytes: &[u8], password: Option<&str>, pages: &[usize], keep: bool) -> anyhow::Result<(lopdf::Document, Base)> {
    if let Some(partial) = lazy::index(input, password).and_then(|i| lazy::Partial::open(i, pages)) {
        return Ok((partial.base.clone(), Base::Partial(Box::new(partial))));
    }
    let doc = load_lopdf(bytes, password)?;
    Ok(if keep { (doc.clone(), Base::Whole(Box::new(doc))) } else { (doc, Base::None) })
}

/// A change to the scanned pictures under an edited scan line: a quad
/// (page space) and the size of the letters in it.
#[derive(Clone, Debug)]
enum ScanOp {
    /// The ink inside taken out.
    Erase { quad: [(f64, f64); 4], size: f64 },
    /// The ink inside moved by `by` (page space): the words after a shorter
    /// replacement close up.
    Shift { quad: [(f64, f64); 4], size: f64, by: (f64, f64) },
}

impl ScanOp {
    fn quad(&self) -> &[(f64, f64); 4] {
        match self {
            ScanOp::Erase { quad, .. } | ScanOp::Shift { quad, .. } => quad,
        }
    }
}

/// The page's resource dictionary (inherited ones included).
fn page_resources(doc: &lopdf::Document, page_id: ObjectId) -> Dictionary {
    let mut id = page_id;
    for _ in 0..64 {
        let Ok(d) = doc.get_dictionary(id) else { break };
        if let Ok(r) = d.get(b"Resources") {
            return deref(doc, r).as_dict().cloned().unwrap_or_default();
        }
        match d.get(b"Parent").and_then(|o| o.as_reference()) {
            Ok(p) => id = p,
            Err(_) => break,
        }
    }
    Dictionary::new()
}

/// Every font page `page_id` draws with: those its resources name, and
/// those of the forms it draws (to a few levels). A font referred to is
/// keyed by its object, one written out in a resource dictionary by the
/// owner of that dictionary and its name there.
fn fonts_used(doc: &lopdf::Document, page_id: ObjectId) -> HashSet<fonts::FontKey> {
    fonts_used_in(page_id, &mut |id| doc.objects.get(&id).map(Cow::Borrowed))
}

/// An object found by number (in a document, or read from the file).
type Look<'l, 'a> = &'l mut dyn FnMut(ObjectId) -> Option<Cow<'a, Object>>;

/// lopdf's `dereference`: references followed (at most 128), `Err` with the
/// object itself if one is missing.
fn dereference_in<'a>(o: Cow<'a, Object>, look: Look<'_, 'a>) -> Result<Cow<'a, Object>, Cow<'a, Object>> {
    let mut cur: Option<Cow<'a, Object>> = None;
    let mut n = 0;
    while let Object::Reference(r) = cur.as_deref().unwrap_or(&o) {
        match look(*r) {
            Some(x) => cur = Some(x),
            None => return Err(o),
        }
        n += 1;
        if n > 128 {
            return Err(o);
        }
    }
    Ok(cur.unwrap_or(o))
}

/// [`fonts::deref`] through `look`.
fn deref_in<'a>(o: Cow<'a, Object>, look: Look<'_, 'a>) -> Cow<'a, Object> {
    dereference_in(o, look).unwrap_or_else(|o| o)
}

/// lopdf's `get_object` through `look`.
fn get_object_in<'a>(id: ObjectId, look: Look<'_, 'a>) -> Option<Cow<'a, Object>> {
    let o = look(id)?;
    dereference_in(o, look).ok()
}

/// [`fonts_used`] with objects found by `look`: in a document, or read
/// from the file without what pages draw.
fn fonts_used_in<'a>(page_id: ObjectId, look: Look<'_, 'a>) -> HashSet<fonts::FontKey> {
    fn in_resources<'a>(res: &Dictionary, owner: ObjectId, depth: usize, seen: &mut HashSet<ObjectId>, out: &mut HashSet<fonts::FontKey>, look: Look<'_, 'a>) {
        if let Ok(f) = res.get(b"Font") {
            if let Ok(fonts) = deref_in(Cow::Owned(f.clone()), look).as_dict() {
                for (name, v) in fonts.iter() {
                    out.insert(match v {
                        Object::Reference(id) => (*id, Vec::new()),
                        _ => (owner, name.clone()),
                    });
                }
            }
        }
        if depth == 0 {
            return;
        }
        let Ok(x) = res.get(b"XObject") else { return };
        let x = deref_in(Cow::Owned(x.clone()), look);
        let Ok(x) = x.as_dict() else { return };
        for v in x.iter().filter_map(|(_, v)| v.as_reference().ok()) {
            if !seen.insert(v) {
                continue;
            }
            let Some(object) = get_object_in(v, look) else { continue };
            let Ok(stream) = object.as_stream() else { continue };
            if stream.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) != Some(b"Form".as_slice()) {
                continue;
            }
            let inner = match stream.dict.get(b"Resources") {
                Ok(r) => deref_in(Cow::Owned(r.clone()), look).as_dict().cloned().unwrap_or_default(),
                Err(_) => res.clone(),
            };
            in_resources(&inner, v, depth - 1, seen, out, look);
        }
    }
    // The page's resources, or those it inherits (as `page_resources`).
    let mut res = Dictionary::new();
    let mut id = page_id;
    for _ in 0..64 {
        let Some(object) = get_object_in(id, look) else { break };
        let Ok(d) = object.as_dict() else { break };
        if let Ok(r) = d.get(b"Resources") {
            res = deref_in(Cow::Owned(r.clone()), look).as_dict().cloned().unwrap_or_default();
            break;
        }
        match d.get(b"Parent").and_then(|o| o.as_reference()) {
            Ok(p) => id = p,
            Err(_) => break,
        }
    }
    let mut out = HashSet::new();
    in_resources(&res, page_id, 4, &mut HashSet::new(), &mut out, look);
    out
}

/// Names of the XObjects of a subtype ("Form", "Image") in a resource dictionary.
fn xobject_names(doc: &lopdf::Document, res: &Dictionary, subtype: &[u8]) -> HashSet<Vec<u8>> {
    let mut out = HashSet::new();
    if let Ok(x) = res.get(b"XObject").map(|o| deref(doc, o)).and_then(|o| o.as_dict()) {
        for (name, v) in x.iter() {
            if let Ok(s) = deref(doc, v).as_stream() {
                if s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(subtype) {
                    out.insert(name.clone());
                }
            }
        }
    }
    out
}

impl<'a, 'b> Session<'a, 'b> {
    /// `text` shaped in installed font `fb` with OpenType `features`.
    fn featured_pieces(&mut self, fb: usize, text: &str, features: &str) -> Vec<Piece> {
        self.ctx.features = fonts::parse_features(features);
        let p = fallback_pieces(&mut self.ctx, fb, text);
        self.ctx.features.clear();
        p
    }

    fn new(pdoc: &'a PdfDocument<'b>, doc: lopdf::Document) -> anyhow::Result<Self> {
        let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
        if page_ids.len() != pdoc.pages().len() as usize {
            bail!("this PDF cannot be edited (its page tree is damaged)");
        }
        Ok(Session { pdoc, doc, page_ids, ctx: Ctx::new(), plans: Vec::new(), learning: false, carry: None, pdfa1: false, pending_aps: Vec::new(), erase: Vec::new(), base: Base::None, page_fonts: HashMap::new() })
    }

    /// Reads page `page` (and what it uses) if it has not been read yet.
    fn ensure(&mut self, page: usize) {
        if let Base::Partial(p) = &mut self.base {
            p.ensure_page(&mut self.doc, page);
        }
    }

    /// Builds (or finds) the plan for content stream `path` of a page.
    fn container(&mut self, plan: &mut PagePlan, po: &PageObjects, path: &[usize]) -> anyhow::Result<usize> {
        if let Some(i) = plan.containers.iter().position(|c| c.path == path) {
            return Ok(i);
        }
        let mut form_rank = 0;
        let (content, resources, xobject, matrix) = if path.is_empty() {
            (self.doc.get_page_content(plan.page_id), page_resources(&self.doc, plan.page_id), None, IDENTITY)
        } else {
            let parent_path = &path[..path.len() - 1];
            let parent = self.container(plan, po, parent_path)?;
            let info = po.container(parent_path).ok_or_else(|| anyhow!("unknown container"))?;
            let rank = info.forms.iter().position(|i| Some(i) == path.last()).ok_or_else(|| anyhow!("unknown form object"))?;
            form_rank = rank;
            let p = &plan.containers[parent];
            p.check()?;
            let op = p.scan.form_dos.get(rank).map(|k| &p.scan.ops[*k]).ok_or_else(|| anyhow!("could not find the form XObject in the content"))?;
            let Some(content::Arg::Name(raw)) = op.args.first() else { bail!("bad Do operator") };
            let name = content::decode_name(raw);
            let xid = p
                .resources
                .get(b"XObject")
                .ok()
                .map(|o| deref(&self.doc, o))
                .and_then(|o| o.as_dict().ok())
                .and_then(|d| d.get(&name).ok())
                .and_then(|o| o.as_reference().ok())
                .ok_or_else(|| anyhow!("the form XObject is not an indirect object"))?;
            let stream = self.doc.get_object(xid)?.as_stream()?.clone();
            let content = stream.decompressed_content().unwrap_or_else(|_| stream.content.clone());
            let matrix = stream
                .dict
                .get(b"Matrix")
                .ok()
                .and_then(|o| deref(&self.doc, o).as_array().ok())
                .filter(|a| a.len() == 6)
                .map(|a| {
                    let v: Vec<f64> = a.iter().map(|o| fonts::obj_num(&self.doc, o).unwrap_or(0.0)).collect();
                    [v[0], v[1], v[2], v[3], v[4], v[5]]
                })
                .unwrap_or(IDENTITY);
            let resources = match stream.dict.get(b"Resources") {
                Ok(r) => deref(&self.doc, r).as_dict().cloned().unwrap_or_default(),
                Err(_) => p.resources.clone(),
            };
            (content, resources, Some(xid), matrix)
        };
        let owner = xobject.unwrap_or(plan.page_id);
        let fonts = resource_fonts(&self.doc, &resources, owner);
        let forms = xobject_names(&self.doc, &resources, b"Form");
        let images = xobject_names(&self.doc, &resources, b"Image");
        let objs = po.text_in(path);
        let vertical: HashSet<Vec<u8>> = fonts.iter().filter(|(_, m)| m.vertical).map(|(k, _)| k.clone()).collect();
        let (scan, scan_error) = match content::scan(&content, &objs, &forms, &images, &vertical, matrix) {
            Ok(s) => (s, None),
            Err(e) => (Scan::ops_only(&content, &forms, &images), Some(e.to_string())),
        };
        if scan_error.is_none() && self.learning {
            let by_index: HashMap<usize, &PObj> = po.objs.iter().filter(|o| o.container() == path).map(|o| (o.index(), o)).collect();
            self.ctx.learn(&scan, &by_index, &fonts);
        }
        plan.containers.push(CPlan {
            path: path.to_vec(),
            content,
            scan,
            scan_error,
            fonts,
            xobject,
            rank: form_rank,
            matrix,
            resources,
            res_dirty: false,
            splices: Vec::new(),
            appended: Vec::new(),
            stamps: Vec::new(),
            tagged: false,
            next_mcid: 0,
            splits: Vec::new(),
            fresh: Vec::new(),
        });
        Ok(plan.containers.len() - 1)
    }

    /// Learns the glyphs of every font on a page.
    fn learn_page(&mut self, page: usize) {
        if !self.ctx.learned_pages.insert(page) {
            return;
        }
        let Ok(p) = self.pdoc.pages().get(page as PdfPageIndex) else { return };
        let Ok(po) = page_objects(&p) else { return };
        let mut plan = PagePlan { page, page_id: self.page_ids[page], containers: Vec::new() };
        let paths: Vec<ObjPath> = po.containers.iter().map(|c| c.path.clone()).collect();
        self.learning = true;
        for path in paths {
            let _ = self.container(&mut plan, &po, &path);
        }
        self.learning = false;
    }

    /// Learns from other pages until `meta`'s font is known to have all of `text`.
    /// Only pages that use the font are read (a long document is not read
    /// page by page for a font found on a few of them).
    fn learn_for(&mut self, meta_key: &fonts::FontKey, text: &str) {
        let chars: HashSet<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
        let missing = |s: &Self| chars.iter().any(|c| !s.ctx.learned.get(meta_key).is_some_and(|l| l.codes.contains_key(c)));
        for page in 0..self.page_ids.len() {
            if !missing(self) {
                break;
            }
            if self.ctx.learned_pages.contains(&page) {
                continue;
            }
            if !self.page_fonts.contains_key(&page) {
                // Read on demand, only the page's resources are looked at
                // (not what it draws).
                let id = self.page_ids[page];
                let used = match &mut self.base {
                    Base::Partial(p) => {
                        let doc = &self.doc;
                        fonts_used_in(id, &mut |o| doc.objects.get(&o).map(Cow::Borrowed).or_else(|| p.head(o).map(Cow::Owned)))
                    }
                    _ => fonts_used(&self.doc, id),
                };
                self.page_fonts.insert(page, used);
            }
            if !self.page_fonts[&page].contains(meta_key) {
                continue;
            }
            // A page read only to learn from is forgotten again, so a long
            // document is not read whole for a font on every page.
            let added = match &mut self.base {
                Base::Partial(p) => p.ensure_page(&mut self.doc, page),
                _ => Vec::new(),
            };
            self.learn_page(page);
            if let (Base::Partial(p), false) = (&mut self.base, added.is_empty()) {
                p.forget(&mut self.doc, page, &added);
            }
        }
    }

    fn edit_page(&mut self, page: usize, edits: &[&TextEdit]) -> anyhow::Result<()> {
        self.ensure(page);
        let ppage = self.pdoc.pages().get(page as PdfPageIndex)?;
        let a = analyse(&ppage)?;
        self.learn_page(page);
        let mut plan = PagePlan { page, page_id: self.page_ids[page], containers: Vec::new() };
        let mut touched: HashSet<ObjPath> = HashSet::new();
        // Text flowing on from the page before (placed after this page's own edits).
        let incoming = self.carry.take();
        for e in edits {
            let objects: &[ObjPath] = match e {
                TextEdit::Replace { objects, .. }
                | TextEdit::Delete { objects, .. }
                | TextEdit::Restyle { objects, .. }
                | TextEdit::Move { objects, .. }
                | TextEdit::Paragraph { objects, .. }
                | TextEdit::StyledRun { objects, .. }
                | TextEdit::Cell { objects, .. } => objects,
                TextEdit::Insert { .. } | TextEdit::Outlined { .. } | TextEdit::Redact { .. } | TextEdit::Image { .. } | TextEdit::InsertImage { .. } | TextEdit::AnnotationText { .. } | TextEdit::Story { .. } | TextEdit::Shape { .. } | TextEdit::InsertShape { .. } | TextEdit::Link { .. } | TextEdit::Comment { .. } | TextEdit::Stamp { .. } | TextEdit::HiddenText { .. } | TextEdit::ScanText { .. } => &[],
            };
            for o in objects {
                if !touched.insert(o.clone()) {
                    bail!("text object {o:?} is edited twice");
                }
            }
            match e {
                TextEdit::Replace { objects, text, fit, .. } => {
                    if text.trim().is_empty() {
                        self.delete(&mut plan, &a, objects)?;
                    } else {
                        self.replace(&mut plan, &a, objects, text, *fit)?;
                    }
                }
                TextEdit::Delete { objects, .. } => self.delete(&mut plan, &a, objects)?,
                TextEdit::Insert { x, y, text, size, color, style, .. } => self.insert(&mut plan, &a, *x, *y, text, *size, *color, style)?,
                TextEdit::Restyle { objects, text, change, fit, .. } => self.restyle(&mut plan, &a, objects, text.as_deref(), change, &[], *fit)?,
                TextEdit::StyledRun { objects, text, spans, fit, .. } => self.restyle(&mut plan, &a, objects, Some(text), &StyleChange::default(), spans, *fit)?,
                TextEdit::Move { objects, dx, dy, .. } => {
                    let v = display_to_page_vec(&a.tf, *dx as f64 * a.tf.width() as f64, *dy as f64 * a.tf.height() as f64);
                    self.move_objects(&mut plan, &a, objects, v)?
                }
                TextEdit::Paragraph { objects, text, fit, push_down, flow, spans, format, .. } => {
                    let wrap = Wrap { fit: *fit, push_down: *push_down, flow: *flow, frame: None, spans: spans.clone(), format: format.clone() };
                    self.paragraph(&mut plan, &a, objects, text, wrap, &mut touched)?
                }
                TextEdit::Cell { x, y, w, h, objects, text, fit, .. } => {
                    let (dw, dh) = (a.tf.width() as f64, a.tf.height() as f64);
                    let cell = [*x as f64 * dw, *y as f64 * dh, (*x + *w) as f64 * dw, (*y + *h) as f64 * dh];
                    self.cell(&mut plan, &a, cell, objects, text, *fit, &mut touched)?
                }
                TextEdit::Redact { x, y, w, h, fill, .. } => {
                    let region = display_box_to_page(&a.tf, [*x, *y, *w, *h]);
                    self.redact(&mut plan, &a, region, fill.unwrap_or([0, 0, 0]))?
                }
                TextEdit::Image { path, change, .. } => self.image(&mut plan, &a, path, change)?,
                TextEdit::InsertImage { x, y, w, h, file, .. } => self.insert_image(&mut plan, &a, [*x, *y, *w, *h], file)?,
                // Made into text in each box before the pages are edited.
                TextEdit::Story { .. } => {}
                TextEdit::Shape { path, change, .. } => self.shape(&mut plan, &a, path, change)?,
                TextEdit::InsertShape { kind, x, y, w, h, fill, stroke, line_width, .. } => self.insert_shape(&mut plan, &a, *kind, [*x, *y, *w, *h], *fill, *stroke, *line_width)?,
                TextEdit::Link { change, .. } => links::apply(&mut self.doc, &self.page_ids, page, change)?,
                TextEdit::Comment { change, .. } => comments::apply(&mut self.doc, &self.page_ids, page, change, self.pdfa1)?,
                TextEdit::Stamp { text, place, margin, size, color, style, angle, opacity, behind, .. } => {
                    self.stamp(&mut plan, &a, text, *place, *margin, *size, *color, style, *angle, *opacity, *behind)?
                }
                TextEdit::AnnotationText { annot, text, .. } => {
                    let page_id = self.page_ids[page];
                    annots::set_text(&mut self.doc, &mut self.ctx, page, page_id, *annot, text, &mut self.pending_aps)?
                }
                TextEdit::Outlined { x, y, w, h, baseline, text, size, color, style, fit, .. } => {
                    self.outlined(&mut plan, &a, [*x, *y, *w, *h], *baseline, text, *size, *color, style, *fit)?
                }
                TextEdit::HiddenText { words, .. } => self.hidden_text(&mut plan, &a, words)?,
                TextEdit::ScanText { at, text, size, color, style, fit, .. } => self.scan_text(&mut plan, &a, &at.clone(), text, *size, *color, style, *fit)?,
            }
        }
        if let Some(carry) = incoming {
            self.flow_in(&mut plan, &a, carry, &mut touched)?;
        }
        if !self.erase.is_empty() {
            self.erase_scan_ink(&mut plan, &a)?;
        }
        self.plans.push(plan);
        Ok(())
    }

    /// The content stream and operators of a run's objects (in content order).
    fn shows_of(&mut self, plan: &mut PagePlan, a: &Analysis, objects: &[ObjPath]) -> anyhow::Result<(usize, Vec<usize>)> {
        let first = objects.first().ok_or_else(|| anyhow!("no text objects given"))?;
        if first.is_empty() {
            bail!("bad object path");
        }
        let container_path = first[..first.len() - 1].to_vec();
        if objects.iter().any(|o| o.len() != first.len() || o[..o.len() - 1] != container_path[..]) {
            bail!("the text objects are in different content streams");
        }
        let c = self.container(plan, &a.po, &container_path)?;
        plan.containers[c].check()?;
        let mut shows = Vec::new();
        for o in objects {
            let idx = *o.last().unwrap();
            let k = plan.containers[c].show_of(idx).ok_or_else(|| anyhow!("text object {o:?} is not part of the content"))?;
            shows.push(k);
        }
        shows.sort_by_key(|k| plan.containers[c].scan.shows[*k].op);
        Ok((c, shows))
    }

    fn delete(&mut self, plan: &mut PagePlan, a: &Analysis, objects: &[ObjPath]) -> anyhow::Result<()> {
        let (c, shows) = self.shows_of(plan, a, objects)?;
        let cp = &mut plan.containers[c];
        for k in shows {
            let sh = &cp.scan.shows[k];
            let op = &cp.scan.ops[sh.op];
            let text = neutralize(sh)?;
            cp.splices.push((op.start, op.end, Out::Parts(vec![Part::Raw(text)])));
        }
        Ok(())
    }

    /// Pieces of `text` in a run's own font, or an installed font.
    fn pieces_for(&mut self, page: usize, plan: &PagePlan, c: usize, sh: &Show, o: &PObj, text: &str) -> anyhow::Result<(Option<usize>, Vec<Piece>)> {
        let cp = &plan.containers[c];
        let meta = cp.fonts.get(&content::decode_name(&sh.font));
        if let Some(meta) = meta {
            if meta.embedded {
                let key = meta.key.clone();
                self.learn_for(&key, text);
            }
            let meta = plan.containers[c].fonts.get(&content::decode_name(&sh.font)).unwrap();
            if let Some(p) = encode_in_font(&mut self.ctx, &self.doc, meta, text) {
                return Ok((None, p));
            }
            let like = fontmatch::sig_of_meta(&mut self.ctx, &self.doc, meta);
            let (fb, p) = fallback_text(&mut self.ctx, page, Some(()), &meta.family, &meta.base, meta.bold, meta.italic, o.serif, o.mono, text, Some(&like))?;
            return Ok((Some(fb), p));
        }
        let (fb, p) = fallback_text(&mut self.ctx, page, Some(()), "Arial", "", o.bold_flag, o.italic_flag, o.serif, o.mono, text, None)?;
        Ok((Some(fb), p))
    }

    fn replace(&mut self, plan: &mut PagePlan, a: &Analysis, objects: &[ObjPath], text: &str, fit: bool) -> anyhow::Result<()> {
        let (c, shows) = self.shows_of(plan, a, objects)?;
        let page = plan.page;
        let first = plan.containers[c].scan.shows[shows[0]].clone();
        let pobjs: Vec<&PObj> = shows.iter().filter_map(|k| a.po.find(&objects_path(&plan.containers[c], *k))).collect();
        let o = *pobjs.first().ok_or_else(|| anyhow!("text object not found"))?;
        let old_text: String = pobjs.iter().map(|o| o.text()).collect();
        let complex = |s: &str| s.chars().any(|c| is_rtl(c) || needs_shaping(c));
        if first.vertical {
            return self.replace_vertical(plan, a, objects, text, fit, None, None);
        }

        // One operator: keep the unchanged start and end exactly as they were.
        if shows.len() == 1 && !complex(text) && !complex(&old_text) {
            if let Some(done) = self.replace_middle(plan, c, &first, o, text, fit)? {
                let cp = &mut plan.containers[c];
                let op = &cp.scan.ops[first.op];
                cp.splices.push((op.start, op.end, done));
                return Ok(());
            }
        }

        // Several operators, or right-to-left / complex text: the run is drawn again.
        let (fb, pieces) = self.pieces_for(page, plan, c, &first, o, text)?;
        let tw = if fb.is_some() { 0.0 } else { first.tw };
        let new_adv = pieces_advance(&pieces, first.size, first.tc, tw, first.th);
        let m = mul(&first.tm(), &first.ctm);
        let ext = pobjs.iter().map(|oo| objects::extent(o, oo)).fold(0.0f64, f64::max);
        let old_adv = ext / x_scale(&m).max(1e-9);
        let th = fit_scale(fit, first.th, old_adv, new_adv);
        let shown = new_adv * th.map(|t| t / first.th).unwrap_or(1.0);
        // Right-to-left text keeps its right end where it was.
        let shift = anchor_shift(a, a.run_of(&objects[0]), text, old_adv, shown);
        let tm = mul(&translate(shift, 0.0), &first.tm());
        let run = SegRun {
            font: fb.map(RunFont::Fallback),
            size: first.size,
            tz: th,
            tm: Some(tm),
            items: pieces.into_iter().map(Item::Piece).collect(),
            base_rise: first.rise,
            ..Default::default()
        };
        self.place_segment(plan, c, &shows, Segment { prefix: quote_prefix(&first, false), reset: false, runs: vec![run], resume: resume(&first), moved: false })
    }

    /// Replaces vertically written text (a column of CJK text): in the run's
    /// own font when it has the characters, else in an installed font set
    /// vertically with its vertical forms. The column keeps its top; with
    /// `fit` a longer text is set smaller to keep its length.
    #[allow(clippy::too_many_arguments)]
    fn replace_vertical(&mut self, plan: &mut PagePlan, a: &Analysis, objects: &[ObjPath], text: &str, fit: bool, display_size: Option<f64>, color: Option<[u8; 3]>) -> anyhow::Result<()> {
        let (c, shows) = self.shows_of(plan, a, objects)?;
        let page = plan.page;
        let first = plan.containers[c].scan.shows[shows[0]].clone();
        let o = a.po.find(&objects_path(&plan.containers[c], shows[0])).cloned().ok_or_else(|| anyhow!("text object not found"))?;
        let old_text: String = shows.iter().filter_map(|k| a.po.find(&objects_path(&plan.containers[c], *k))).map(|o| o.text()).collect();
        let meta = plan.containers[c].fonts.get(&content::decode_name(&first.font)).cloned();
        if let Some(m) = meta.as_ref().filter(|m| m.embedded) {
            self.learn_for(&m.key.clone(), text);
        }
        let own = meta.as_ref().and_then(|m| encode_in_font(&mut self.ctx, &self.doc, m, text));
        let vadv = meta.as_ref().map(|m| m.vadvance).unwrap_or(1.0);
        let (fb, pieces, adv) = match own {
            Some(p) => (None, p, vadv),
            None => {
                let (family, base, bold, italic) = meta.as_ref().map(|m| (m.family.clone(), m.base.clone(), m.bold, m.italic)).unwrap_or_else(|| ("MS Gothic".into(), String::new(), o.bold_flag, o.italic_flag));
                let probe: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let (used, font) = fonts::fallback_font(&family, &base, bold, italic, o.serif, o.mono, &probe, None).ok_or_else(|| anyhow!("no installed font can show “{text}”"))?;
                self.ctx.note_substitution(page, if base.is_empty() { &family } else { &base }, &used);
                let fb = self.ctx.fallback_in(&used, font, true);
                (Some(fb), fonts::fallback_pieces(&mut self.ctx, fb, text), 1.0)
            }
        };
        let mut size = first.size;
        if let Some(d) = display_size {
            if o.size > 0.0 {
                size *= d / o.size as f64;
            }
        }
        // Lengths down the column (text space at the operator's size).
        let glyphs = |p: &[Piece]| p.iter().filter(|x| matches!(x, Piece::Glyph { .. })).count() as f64;
        let new_len = glyphs(&pieces) * (adv * size + first.tc) + pieces.iter().map(|x| if let Piece::Gap(e) = x { e * size } else { 0.0 }).sum::<f64>();
        let old_len = old_text.chars().filter(|c| !c.is_whitespace()).count() as f64 * (vadv * first.size + first.tc);
        if fit && new_len > old_len && new_len > 0.0 {
            size *= old_len / new_len;
        }
        // The operator's own font is set again when the size changes.
        let font = fb.map(RunFont::Fallback).or_else(|| ((size - first.size).abs() > 1e-9).then(|| RunFont::Res(first.font.clone())));
        let run = SegRun { font, size, color, tm: Some(first.tm()), items: pieces.into_iter().map(Item::Piece).collect(), base_rise: first.rise, ..Default::default() };
        self.place_segment(plan, c, &shows, Segment { prefix: quote_prefix(&first, false), reset: false, runs: vec![run], resume: resume(&first), moved: false })
    }

    /// Replaces only the changed middle of one operator's text.
    fn replace_middle(&mut self, plan: &mut PagePlan, c: usize, first: &Show, o: &PObj, text: &str, fit: bool) -> anyhow::Result<Option<Out>> {
        let page = plan.page;
        let Some(meta) = plan.containers[c].fonts.get(&content::decode_name(&first.font)) else { return Ok(None) };
        let Some(len) = meta.code_len else { return Ok(None) };
        let mut toks = Vec::new();
        for p in &first.parts {
            match p {
                content::Arg::Num(n) => toks.push(Tok::Kern(*n)),
                content::Arg::Str(b) => toks.extend(split_codes(b, len).into_iter().map(Tok::Code)),
                _ => {}
            }
        }
        let n_codes = toks.iter().filter(|t| matches!(t, Tok::Code(_))).count();
        let real: Vec<char> = o.seq.iter().filter(|(_, g)| !g).map(|(c, _)| *c).collect();
        if n_codes != real.len() {
            return Ok(None);
        }
        let old: Vec<char> = o.seq.iter().map(|(c, _)| *c).collect();
        let new: Vec<char> = text.chars().collect();
        let mut p = 0;
        while p < old.len() && p < new.len() && old[p] == new[p] {
            p += 1;
        }
        let mut sfx = 0;
        while sfx < old.len() - p && sfx < new.len() - p && old[old.len() - 1 - sfx] == new[new.len() - 1 - sfx] {
            sfx += 1;
        }
        if p == old.len() && p == new.len() {
            return Ok(Some(Out::Parts(vec![Part::Raw(op_text(&plan.containers[c], first))])));
        }
        let codes_before = |n: usize| o.seq[..n].iter().filter(|(_, g)| !g).count();
        let cp_ = codes_before(p);
        let cs = n_codes - codes_before(old.len() - sfx);
        let code_pos: Vec<usize> = toks.iter().enumerate().filter(|(_, t)| matches!(t, Tok::Code(_))).map(|(i, _)| i).collect();
        let mut pre_end = if cp_ == 0 { code_pos.first().copied().unwrap_or(toks.len()) } else { code_pos[cp_ - 1] + 1 };
        if p > 0 && o.seq[p - 1].1 {
            while pre_end < toks.len() && matches!(toks[pre_end], Tok::Kern(_)) {
                pre_end += 1;
            }
        }
        let mut suf_start = if cs == 0 { code_pos.last().map(|i| i + 1).unwrap_or(toks.len()) } else { code_pos[n_codes - cs] };
        if sfx > 0 && o.seq[old.len() - sfx].1 {
            while suf_start > pre_end && matches!(toks[suf_start - 1], Tok::Kern(_)) {
                suf_start -= 1;
            }
        }
        let suf_start = suf_start.max(pre_end);
        let middle: String = new[p..new.len() - sfx].iter().collect();
        let (prefix, suffix) = (toks[..pre_end].to_vec(), toks[suf_start..].to_vec());
        let width_of = |ctx: &Ctx, toks: &[Tok], chars: &[char]| tokens_advance(ctx, meta, first, toks, chars);
        let old_adv = width_of(&self.ctx, &toks, &real);
        if meta.embedded {
            let key = meta.key.clone();
            self.learn_for(&key, &middle);
        }
        let meta = plan.containers[c].fonts.get(&content::decode_name(&first.font)).unwrap();
        let mut parts = vec![Part::Raw(quote_prefix(first, true))];
        let (pieces, fb) = match encode_in_font(&mut self.ctx, &self.doc, meta, &middle) {
            Some(p) => (p, None),
            None => {
                let like = fontmatch::sig_of_meta(&mut self.ctx, &self.doc, meta);
                let (fb, p) = fallback_text(&mut self.ctx, page, Some(()), &meta.family, &meta.base, meta.bold, meta.italic, o.serif, o.mono, &middle, Some(&like))?;
                (p, Some(fb))
            }
        };
        let new_adv = width_of(&self.ctx, &prefix, &real[..cp_])
            + pieces_advance(&pieces, first.size, first.tc, if fb.is_some() { 0.0 } else { first.tw }, first.th)
            + width_of(&self.ctx, &suffix, &real[real.len() - cs..]);
        let th = fit_scale(fit, first.th, old_adv, new_adv);
        if let Some(th) = th {
            parts.push(Part::Raw(format!("{} Tz ", fmt(th * 100.0))));
        }
        let items = |toks: Vec<Tok>| toks.into_iter().map(Item::Tok).collect::<Vec<_>>();
        match fb {
            None => {
                let mut all = items(prefix);
                all.extend(pieces.into_iter().map(Item::Piece));
                all.extend(items(suffix));
                parts.push(Part::Tj(all, first.size, first.rise));
            }
            Some(fb) => {
                parts.push(Part::Tj(items(prefix), first.size, first.rise));
                parts.push(Part::Tf(RunFont::Fallback(fb), first.size));
                parts.push(Part::Tj(pieces.into_iter().map(Item::Piece).collect(), first.size, first.rise));
                parts.push(Part::Tf(RunFont::Res(first.font.clone()), first.size));
                parts.push(Part::Tj(items(suffix), first.size, first.rise));
            }
        }
        if th.is_some() {
            parts.push(Part::Raw(format!(" {} Tz", fmt(first.th * 100.0))));
        }
        Ok(Some(Out::Parts(parts)))
    }

    /// Draws `seg` where the first operator was and removes the others.
    fn place_segment(&mut self, plan: &mut PagePlan, c: usize, shows: &[usize], seg: Segment) -> anyhow::Result<()> {
        let cp = &mut plan.containers[c];
        let first = &cp.scan.shows[shows[0]];
        let op = &cp.scan.ops[first.op];
        cp.splices.push((op.start, op.end, Out::Seg(seg)));
        for &k in &shows[1..] {
            let sh = &cp.scan.shows[k];
            let op = &cp.scan.ops[sh.op];
            let text = neutralize(sh)?;
            cp.splices.push((op.start, op.end, Out::Parts(vec![Part::Raw(text)])));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert(&mut self, plan: &mut PagePlan, a: &Analysis, x: f32, y: f32, text: &str, size: f32, color: [u8; 3], style: &NewTextStyle) -> anyhow::Result<()> {
        let (dw, dh) = (a.tf.width() as f64, a.tf.height() as f64);
        let size = size as f64;
        let max = style.width.filter(|w| *w > 0.0).map(|w| w as f64 * dw);
        let page = plan.page;
        let mut measure = |t: &str| -> anyhow::Result<f64> { Ok(self.new_text_parts(page, style, size, t)?.iter().map(|p| p.2).sum()) };
        // Lines: those of the text, wrapped at word boundaries in a box. A
        // line separator (U+2028) breaks a line inside a paragraph. Lines
        // that end inside their paragraph are justified when asked.
        let mut lines: Vec<(String, f64)> = Vec::new();
        let mut inner: Vec<bool> = Vec::new();
        for para in text.split('\n') {
            let para = para.trim_end_matches('\r');
            let mut pieces: Vec<&str> = para.split('\u{2028}').collect();
            // A separator at the end: the paragraph goes on in another box.
            let goes_on = pieces.len() > 1 && pieces.last() == Some(&"");
            if goes_on {
                pieces.pop();
            }
            for (pi, para) in pieces.iter().enumerate() {
                let start = lines.len();
                let Some(max) = max.filter(|_| !para.contains('\t')) else {
                    lines.push((para.to_string(), 0.0));
                    inner.push(pi + 1 < pieces.len() || goes_on);
                    continue;
                };
                let mut line = String::new();
                let mut width = 0.0;
                for word in para.split_whitespace() {
                    let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
                    let w = measure(&candidate)?;
                    if w > max && !line.is_empty() {
                        lines.push((std::mem::take(&mut line), width));
                        width = measure(word)?;
                        line = word.to_string();
                    } else {
                        line = candidate;
                        width = w;
                    }
                }
                lines.push((line, width));
                let end = lines.len();
                inner.extend((start..end).map(|i| i + 1 < end || pi + 1 < pieces.len() || goes_on));
            }
        }
        // What to draw: (x from the box's left, line, text, leader).
        let mut ops: Vec<(f64, usize, String, bool)> = Vec::new();
        for (i, (line, w)) in lines.iter().enumerate() {
            if line.contains('\t') {
                // Pieces placed on the tab stops, leaders filling the gaps.
                let mut cursor = 0.0;
                let space = measure(" ")?.max(0.2 * size);
                for (k, piece) in line.split('\t').enumerate() {
                    let pw = if piece.is_empty() { 0.0 } else { measure(piece)? };
                    let (start, leader) = if k == 0 {
                        (0.0, None)
                    } else {
                        let stop = style.tabs.iter().find(|t| t.pos as f64 > cursor + 0.5).copied().unwrap_or_else(|| TabStop { pos: ((cursor / 36.0).floor() as f32 + 1.0) * 36.0, ..Default::default() });
                        let at = stop.pos as f64;
                        let start = match stop.kind {
                            TabKind::Left => at,
                            TabKind::Right => at - pw,
                            TabKind::Center => at - pw / 2.0,
                            TabKind::Decimal => {
                                let point = piece.rfind(['.', ',']).filter(|p| piece[p + 1..].chars().all(|c| c.is_ascii_digit())).unwrap_or(piece.len());
                                at - if point == 0 { 0.0 } else { measure(&piece[..point])? }
                            }
                        };
                        (start.max(cursor + if cursor > 0.0 { space } else { 0.0 }), stop.leader)
                    };
                    if let Some(ch) = leader.filter(|c| !c.is_whitespace()) {
                        // Leader characters on a grid, so they line up from line to line.
                        let lw = measure(&ch.to_string())?.max(0.1 * size);
                        let first = ((cursor + space) / lw).ceil();
                        let n = ((start - space) / lw).floor() - first;
                        if n >= 1.0 {
                            ops.push((first * lw, i, std::iter::repeat_n(ch, n as usize).collect(), true));
                        }
                    }
                    if !piece.is_empty() {
                        ops.push((start, i, piece.to_string(), false));
                    }
                    cursor = start + pw;
                }
                continue;
            }
            if let (Some(Align::Justify), Some(m), true) = (style.align, max, inner[i]) {
                // Words spread to fill the line.
                let words: Vec<&str> = line.split(' ').filter(|w| !w.is_empty()).collect();
                if words.len() > 1 {
                    let widths = words.iter().map(|w| measure(w)).collect::<anyhow::Result<Vec<f64>>>()?;
                    let gap = (m - widths.iter().sum::<f64>()) / (words.len() - 1) as f64;
                    if gap > 0.0 && gap < 0.6 * size + 4.0 * (*w - widths.iter().sum::<f64>()) / (words.len() - 1) as f64 {
                        let mut x = 0.0;
                        for (word, ww) in words.iter().zip(&widths) {
                            ops.push((x, i, word.to_string(), false));
                            x += ww + gap;
                        }
                        continue;
                    }
                }
            }
            let shift = match (style.align, max) {
                (Some(Align::Center), Some(m)) => ((m - w) / 2.0).max(0.0),
                (Some(Align::Right), Some(m)) => (m - w).max(0.0),
                _ => 0.0,
            };
            ops.push((shift, i, line.clone(), false));
        }
        let pitch = 1.2 * size;
        let plain = NewTextStyle { underline: false, strike: false, ..style.clone() };
        for (dx, i, t, leader) in ops {
            let baseline = y as f64 * dh + 0.8 * size + i as f64 * pitch;
            let tabbed = lines[i].0.contains('\t');
            self.draw_text(plan, a, x as f64 * dw + dx, baseline, &t, size, color, if leader { &plain } else { style }, if tabbed { None } else { max })?;
        }
        Ok(())
    }

    /// New text on the page (display points), drawn after everything else.
    #[allow(clippy::too_many_arguments)]
    fn draw_text(&mut self, plan: &mut PagePlan, a: &Analysis, px: f64, baseline: f64, text: &str, size: f64, color: [u8; 3], style: &NewTextStyle, max_width: Option<f64>) -> anyhow::Result<()> {
        if text.trim().is_empty() {
            return Ok(());
        }
        let parts = self.new_text_parts(plan.page, style, size, text)?;
        let tf = &a.tf;
        let o = tf.to_user(px as f32, baseline as f32);
        let r = tf.to_user(px as f32 + 1.0, baseline as f32);
        let u = tf.to_user(px as f32, baseline as f32 - 1.0);
        let m: Mat = [(r.0 - o.0) as f64, (r.1 - o.1) as f64, (u.0 - o.0) as f64, (u.1 - o.1) as f64, o.0 as f64, o.1 as f64];
        let width: f64 = parts.iter().map(|p| p.2).sum();
        let tz = max_width.filter(|w| *w > 0.0 && width > *w * 1.01).map(|w| (w / width).max(0.5));
        let c = self.container(plan, &a.po, &[])?;
        let shown = width * tz.unwrap_or(1.0);
        let mut deco = Vec::new();
        if style.underline {
            deco.push(Deco { x0: 0.0, x1: shown, y: -0.12 * size, thick: 0.055 * size, color });
        }
        if style.strike {
            deco.push(Deco { x0: 0.0, x1: shown, y: 0.28 * size, thick: 0.05 * size, color });
        }
        // Each part (small capitals are smaller) is set where the one before ends.
        let mut runs = Vec::new();
        let mut x = 0.0;
        for (k, (fb, pieces, adv, sz)) in parts.into_iter().enumerate() {
            let mut mk = m;
            mk[4] += m[0] * x;
            mk[5] += m[1] * x;
            x += adv * tz.unwrap_or(1.0);
            let deco = if k == 0 { std::mem::take(&mut deco) } else { Vec::new() };
            runs.push(SegRun { font: Some(RunFont::Fallback(fb)), size: sz, color: Some(color), tz, tm: Some(mk), items: pieces.into_iter().map(Item::Piece).collect(), deco, ..Default::default() });
        }
        plan.containers[c].appended.push(Out::Block(Segment { prefix: String::new(), reset: false, runs, resume: String::new(), moved: false }));
        Ok(())
    }

    /// Invisible words, each on its baseline and stretched to its width.
    fn hidden_text(&mut self, plan: &mut PagePlan, a: &Analysis, words: &[HiddenWord]) -> anyhow::Result<()> {
        let style = NewTextStyle::default();
        let mut runs = Vec::new();
        for w in words {
            if w.text.trim().is_empty() || !(w.size > 0.0 && w.width > 0.0) || !(w.x.is_finite() && w.y.is_finite() && w.angle.is_finite()) {
                continue;
            }
            let at = (w.x as f64 * a.tf.width() as f64, w.y as f64 * a.tf.height() as f64);
            let mut more = self.turned_runs(plan.page, a, at, w.angle as f64, w.text.trim_start(), w.size as f64, None, &style, Fit::Exactly(w.width as f64))?;
            if runs.is_empty() {
                // Render mode 3: neither filled nor stroked.
                if let Some(r) = more.first_mut() {
                    r.render = Some(3);
                }
            }
            runs.extend(more);
        }
        if runs.is_empty() {
            return Ok(());
        }
        let c = self.container(plan, &a.po, &[])?;
        plan.containers[c].appended.push(Out::Block(Segment { prefix: String::new(), reset: true, runs, resume: String::new(), moved: false }));
        Ok(())
    }

    /// Runs drawing `text` from `at` (displayed page, points) along a
    /// baseline turned `angle` degrees counter-clockwise, in installed fonts.
    /// The width is the text's own, or exactly `Fit::Exactly`; spaces at
    /// the end of the text do not count.
    #[allow(clippy::too_many_arguments)]
    fn turned_runs(&mut self, page: usize, a: &Analysis, at: (f64, f64), angle: f64, text: &str, size: f64, color: Option<[u8; 3]>, style: &NewTextStyle, fit: Fit) -> anyhow::Result<Vec<SegRun>> {
        if text.trim().is_empty() || size <= 0.0 {
            return Ok(Vec::new());
        }
        let natural: f64 = self.new_text_parts(page, style, size, text.trim_end())?.iter().map(|p| p.2).sum();
        if natural <= 0.0 {
            return Ok(Vec::new());
        }
        let tz = match fit {
            Fit::Natural => None,
            Fit::Exactly(w) => Some((w / natural).clamp(0.05, 20.0)),
        };
        let parts = self.new_text_parts(page, style, size, text)?;
        let user = |x: f64, y: f64| {
            let p = a.tf.to_user(x as f32, y as f32);
            (p.0 as f64, p.1 as f64)
        };
        let th = angle.to_radians();
        let (u, v) = ((th.cos(), -th.sin()), (-th.sin(), -th.cos()));
        let o = user(at.0, at.1);
        let r = user(at.0 + u.0, at.1 + u.1);
        let up = user(at.0 + v.0, at.1 + v.1);
        let m: Mat = [r.0 - o.0, r.1 - o.1, up.0 - o.0, up.1 - o.1, o.0, o.1];
        let shown = natural * tz.unwrap_or(1.0);
        let mut deco = Vec::new();
        if let Some(color) = color {
            if style.underline {
                deco.push(Deco { x0: 0.0, x1: shown, y: -0.12 * size, thick: 0.055 * size, color });
            }
            if style.strike {
                deco.push(Deco { x0: 0.0, x1: shown, y: 0.28 * size, thick: 0.05 * size, color });
            }
        }
        let mut runs = Vec::new();
        let mut x = 0.0;
        for (k, (fb, pieces, adv, sz)) in parts.into_iter().enumerate() {
            let mut mk = m;
            mk[4] = o.0 + m[0] * x;
            mk[5] = o.1 + m[1] * x;
            x += adv * tz.unwrap_or(1.0);
            let deco = if k == 0 { std::mem::take(&mut deco) } else { Vec::new() };
            runs.push(SegRun { font: Some(RunFont::Fallback(fb)), size: sz, color, tz, tm: Some(mk), items: pieces.into_iter().map(Item::Piece).collect(), deco, ..Default::default() });
        }
        Ok(runs)
    }

    /// A line of a scan rewritten. Only the words that change are: their ink
    /// is taken out of the pictures (once the page's edits are known),
    /// invisible text over them removed, and the new words written in their
    /// place along the line, each in the style of the word it replaces; the
    /// words before and after stay as scanned. The words after move as
    /// pixels: up to shorter new words, on (into the free space at the
    /// line's end, and closer together) from longer ones. Only when that is
    /// not enough is the rest of the line rewritten too.
    #[allow(clippy::too_many_arguments)]
    fn scan_text(&mut self, plan: &mut PagePlan, a: &Analysis, at: &ScanBox, text: &str, size: f32, color: [u8; 3], style: &NewTextStyle, fit: bool) -> anyhow::Result<()> {
        let (pw, ph) = (a.tf.width(), a.tf.height());
        let size = size.max(1.0);
        let old = &at.words;
        let new: Vec<&str> = text.split_whitespace().collect();
        let (n, m) = (old.len(), new.len());
        // Unchanged words at the start (p) and the end (q).
        let mut p = 0;
        while p < n && p < m && old[p].text == new[p] {
            p += 1;
        }
        let mut q = 0;
        while q < n - p && q < m - p && old[n - 1 - q].text == new[m - 1 - q] {
            q += 1;
        }
        if n > 0 && p == n && m == n {
            return Ok(());
        }
        // The words kept as they were, before the line may be rewritten
        // further: written again, they keep their own style.
        let (p_keep, q_keep) = (p, q);
        // The usual gap between words.
        let mut gaps: Vec<f32> = old.windows(2).map(|w| w[1].start - w[0].end).filter(|g| *g > 0.0).collect();
        gaps.sort_by(f32::total_cmp);
        let gap = gaps.get(gaps.len() / 2).copied().unwrap_or(0.28 * size);
        // Words added at the very start move the line: it is rewritten.
        if n == 0 || (p == 0 && p == n - q) {
            p = 0;
            q = 0;
        }
        // The style of each new word: a kept word's own, and for new words
        // most of those they replace (or the word before them).
        type WordStyle = (bool, bool, Option<[u8; 3]>);
        let own = |w: &ScanWord| -> WordStyle { (w.bold, w.italic, w.color) };
        let middle: WordStyle = {
            let src: &[ScanWord] = if p_keep < n - q_keep {
                &old[p_keep..n - q_keep]
            } else if p_keep > 0 {
                &old[p_keep - 1..p_keep]
            } else {
                &old[n - q_keep..(n - q_keep + 1).min(n)]
            };
            if src.is_empty() {
                (style.bold, style.italic, None)
            } else {
                let bold = src.iter().filter(|w| w.bold).count() * 2 > src.len();
                let italic = src.iter().filter(|w| w.italic).count() * 2 > src.len();
                let color = src.first().and_then(|w| w.color).filter(|c| src.iter().all(|w| w.color == Some(*c)));
                (bold, italic, color)
            }
        };
        let style_of = |k: usize| -> WordStyle {
            if k < p_keep {
                own(&old[k])
            } else if k + q_keep >= m {
                own(&old[n - (m - k)])
            } else if n - q_keep - p_keep == m - q_keep - p_keep {
                // Word for word: each takes the style of the one it replaces.
                own(&old[k])
            } else {
                middle
            }
        };
        let styled = |ws: WordStyle| NewTextStyle { bold: ws.0, italic: ws.1, ..style.clone() };
        // The new words in pieces of one style each, measured as drawn.
        let pieces_of = |p: usize, q: usize| -> Vec<(String, WordStyle)> {
            let mut pieces: Vec<(String, WordStyle)> = Vec::new();
            for k in p..m - q {
                match pieces.last_mut() {
                    Some((t, ws)) if *ws == style_of(k) => {
                        t.push(' ');
                        t.push_str(new[k]);
                    }
                    _ => pieces.push((new[k].to_string(), style_of(k))),
                }
            }
            pieces
        };
        let measure = |s: &mut Self, pieces: &[(String, WordStyle)]| -> anyhow::Result<Vec<f64>> {
            let mut widths = Vec::new();
            for (t, ws) in pieces {
                widths.push(s.new_text_parts(plan.page, &styled(*ws), size as f64, t)?.iter().map(|p| p.2).sum::<f64>());
            }
            Ok(widths)
        };
        let natural_of = |widths: &[f64]| widths.iter().sum::<f64>() + gap as f64 * widths.len().saturating_sub(1) as f64;
        let start_of = |p: usize, q: usize| if p < n - q { old.get(p).map(|w| w.start).unwrap_or(0.0) } else if p > 0 { old[p - 1].end + gap } else { 0.0 };
        let mut pieces = pieces_of(p, q);
        let mut widths = measure(self, &pieces)?;
        // How far each unchanged word after the new ones moves right.
        let mut push: Vec<f32> = Vec::new();
        if q > 0 {
            let room = old[n - q].start - gap - start_of(p, q);
            let w = natural_of(&widths) as f32;
            if w > room {
                // A longer replacement moves the words after it: into the
                // free space at the line's end, and a little closer
                // together; what is still missing is condensed, a little.
                let free = (at.width - old[n - 1].end).max(0.0) + at.room;
                // (Only gaps of the usual width: a wider one may hold ink
                // OCR did not read, a formula's part, which must not be
                // covered.)
                let tight: Vec<f32> = (n - q..n - 1)
                    .map(|k| old[k + 1].start - old[k].end)
                    .map(|g| if g <= 1.6 * gap { (g - 0.7 * gap).max(0.0) } else { 0.0 })
                    .collect();
                let most = free + tight.iter().sum::<f32>();
                let s = (w - room).min(most);
                if w <= room + s + 0.01 || (fit && w * 0.85 <= room + s) {
                    let mut d = s;
                    push.push(d);
                    for t in &tight {
                        d = (d - t).max(0.0);
                        push.push(d);
                    }
                } else {
                    q = 0;
                    pieces = pieces_of(p, q);
                    widths = measure(self, &pieces)?;
                }
            }
        }
        let start = start_of(p, q);
        let pushed = push.first().copied().unwrap_or(0.0);
        let limit = if q > 0 { old[n - q].start + pushed - gap } else { at.width.max(start) };
        let user = |x: f64, y: f64| {
            let p = a.tf.to_user(x as f32, y as f32);
            (p.0 as f64, p.1 as f64)
        };
        // Pads: a little more along the line, for the marks a scan's
        // compression leaves beside letters.
        let (hpad, vpad) = ((0.12 * size as f64).max(0.5), (0.06 * size as f64).max(0.5));
        // The old words' ink (all the line's, when its words are not known).
        if p < n - q || n == 0 {
            let end = if n == 0 { at.width } else { old[n - q - 1].end };
            let corners = at.part(start, end, pw, ph).corners(pw as f64, ph as f64, hpad, vpad);
            self.erase.push(ScanOp::Erase { quad: corners.map(|(x, y)| user(x, y)), size: size as f64 });
            // An OCR text layer over them goes with them, and text an
            // earlier edit wrote there.
            let hidden = text_inside(a, &corners, true);
            if !hidden.is_empty() {
                self.delete(plan, a, &hidden)?;
            }
        }
        // The unchanged words after the new ones move: up to a shorter
        // replacement (together), or on from a longer one (each by its own
        // amount); their text layer moves with them.
        let natural = natural_of(&widths);
        let mut moves: Vec<(usize, usize, f32)> = Vec::new();
        if q > 0 && push.is_empty() {
            let w = natural.min((limit - start) as f64) as f32;
            let target = if pieces.is_empty() { start } else { start + w + gap };
            let delta = target - old[n - q].start;
            if delta < -0.3 * gap {
                moves.push((n - q, n, delta));
            }
        }
        // Words moving by the same amount move together.
        for (i, d) in push.iter().enumerate() {
            if *d <= 0.05 * size {
                break;
            }
            match moves.last_mut() {
                Some((_, to, by)) if (*by - d).abs() < 0.01 => *to += 1,
                _ => moves.push((n - q + i, n - q + i + 1, *d)),
            }
        }
        for &(from, to, delta) in &moves {
            // With the gap after them (ink OCR did not read there goes
            // along), short of the next word.
            let end = if to == n { at.width.max(old[n - 1].end) } else { (old[to].start - hpad as f32 - 0.3).max(old[to - 1].end) };
            let corners = at.part(old[from].start, end, pw, ph).corners(pw as f64, ph as f64, hpad, vpad);
            let th = (at.angle as f64).to_radians();
            let d = (delta as f64 * th.cos(), -(delta as f64) * th.sin());
            let (o, t) = (user(corners[0].0, corners[0].1), user(corners[0].0 + d.0, corners[0].1 + d.1));
            self.erase.push(ScanOp::Shift { quad: corners.map(|(x, y)| user(x, y)), size: size as f64, by: (t.0 - o.0, t.1 - o.1) });
            let hidden = text_inside(a, &corners, false);
            if !hidden.is_empty() {
                self.delete(plan, a, &hidden)?;
                let words: Vec<HiddenWord> = (from..to)
                    .map(|k| {
                        let wd = &old[k];
                        let b = at.part(wd.start + delta, wd.end + delta, pw, ph);
                        HiddenWord { text: if k + 1 < n { format!("{} ", wd.text) } else { wd.text.clone() }, x: b.x, y: b.y, width: wd.end - wd.start, size, angle: at.angle }
                    })
                    .collect();
                self.hidden_text(plan, a, &words)?;
            }
        }
        if let Ok(page) = self.doc.get_object_mut(plan.page_id).and_then(|o| o.as_dict_mut()) {
            page.set(SCAN_MARK, true);
        }
        // The new words, the scan's gap between words, condensed together
        // when they must fit.
        let room = (limit - start) as f64;
        let squeeze = if (q > 0 || fit) && natural > room && natural > 0.0 { (room / natural).max(0.5) } else { 1.0 };
        let mut runs = Vec::new();
        let mut along = start as f64;
        for ((t, ws), wd) in pieces.iter().zip(&widths) {
            let place = at.part(along as f32, limit, pw, ph);
            let fit = if squeeze < 1.0 { Fit::Exactly(wd * squeeze) } else { Fit::Natural };
            runs.extend(self.turned_runs(plan.page, a, (place.x as f64 * pw as f64, place.y as f64 * ph as f64), at.angle as f64, t, size as f64, Some(ws.2.unwrap_or(color)), &styled(*ws), fit)?);
            along += (wd + gap as f64) * squeeze;
        }
        if !runs.is_empty() {
            let c = self.container(plan, &a.po, &[])?;
            plan.containers[c].appended.push(Out::Block(Segment { prefix: String::new(), reset: true, runs, resume: String::new(), moved: false }));
        }
        Ok(())
    }

    /// Takes the ink of the scan lines edited on this page out of the
    /// pictures under them: each picture is replaced by a copy (stored as
    /// the picture was: JPEG, grey or black-and-white).
    fn erase_scan_ink(&mut self, plan: &mut PagePlan, a: &Analysis) -> anyhow::Result<()> {
        let lines = std::mem::take(&mut self.erase);
        let bbox = |q: &[(f64, f64); 4]| {
            let xs = q.map(|p| p.0);
            let ys = q.map(|p| p.1);
            [xs.iter().copied().fold(f64::MAX, f64::min), ys.iter().copied().fold(f64::MAX, f64::min), xs.iter().copied().fold(f64::MIN, f64::max), ys.iter().copied().fold(f64::MIN, f64::max)]
        };
        let containers: Vec<(ObjPath, Vec<usize>)> = a.po.containers.iter().map(|c| (c.path.clone(), c.images.clone())).collect();
        let mut done = 0;
        for (path, image_objs) in containers {
            for (k, idx) in image_objs.iter().enumerate() {
                let mut ipath = path.clone();
                ipath.push(*idx);
                let Some(img) = a.po.images.iter().find(|i| i.path == ipath) else { continue };
                let mine: Vec<&ScanOp> = lines.iter().filter(|op| inside_share(bbox(op.quad()), img.rect) > 0.0).collect();
                if mine.is_empty() {
                    continue;
                }
                let c = self.container(plan, &a.po, &path)?;
                let cp = &plan.containers[c];
                let Some(&op_index) = cp.scan.image_ops.get(k) else { continue };
                let op = cp.scan.ops[op_index].clone();
                let Some(content::Arg::Name(raw)) = op.args.first().filter(|_| op.name != b"BI") else { continue };
                let name = content::decode_name(raw);
                let Some(xid) = cp
                    .resources
                    .get(b"XObject")
                    .ok()
                    .map(|o| deref(&self.doc, o))
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|d| d.get(&name).ok())
                    .and_then(|o| o.as_reference().ok())
                else {
                    continue;
                };
                let new_id = self.erase_image_ink(plan.page, &ipath, xid, &mul(&img.matrix, &img.to_page), &mine)?;
                let cp = &mut plan.containers[c];
                let new_name = cp.resource_name(&self.doc, b"XObject", new_id);
                cp.splices.push((op.start, op.end, Out::Parts(vec![Part::Raw(format!("{} Do", write_name(&new_name)))])));
                done += 1;
            }
        }
        if done == 0 {
            self.ctx.note(format!("Page {}: no scanned picture under the edited text; the old letters were not taken out.", plan.page + 1));
        }
        Ok(())
    }

    /// A copy of picture `xid` with the ink inside `lines` (page space)
    /// taken out.
    fn erase_image_ink(&mut self, page: usize, path: &[usize], xid: ObjectId, unit_to_page: &Mat, lines: &[&ScanOp]) -> anyhow::Result<ObjectId> {
        let old = self.doc.get_object(xid)?.as_stream()?.clone();
        let get = |k: &[u8]| old.dict.get(k).ok().map(|o| deref(&self.doc, o).clone());
        if get(b"ImageMask").and_then(|o| o.as_bool().ok()) == Some(true) {
            bail!("the scan is stored as a stencil mask, which cannot be edited yet");
        }
        let bits = get(b"BitsPerComponent").and_then(|o| o.as_i64().ok()).unwrap_or(8);
        let filter = get(b"Filter").map(|f| format!("{f:?}")).unwrap_or_default();
        let space = get(b"ColorSpace").map(|f| format!("{f:?}")).unwrap_or_default();
        // Pictures with their own decoding are read as PDFium draws them.
        let mut decoded = if bits == 1 || get(b"Decode").is_some() || space.contains("Indexed") || space.contains("Separation") || space.contains("DeviceN") {
            self.processed_image(page, path)?
        } else {
            self.decoded_image(page, path)?
        };
        // PDFium draws a picture the size it has on the page, which can be
        // a pixel or two off its own: written back, every pixel would move.
        // Then the picture as stored is read, at its own size, the way up
        // PDFium draws it (a 1-bit picture's black may be stored as 1).
        let native = (get(b"Width").and_then(|o| o.as_i64().ok()).unwrap_or(0), get(b"Height").and_then(|o| o.as_i64().ok()).unwrap_or(0));
        if (decoded.width() as i64, decoded.height() as i64) != native {
            if let Ok(raw) = self.decoded_image(page, path) {
                if (raw.width() as i64, raw.height() as i64) == native {
                    let mean = |im: &image::DynamicImage| {
                        let g = im.to_luma8();
                        g.pixels().map(|p| p.0[0] as f64).sum::<f64>() / (g.len().max(1)) as f64
                    };
                    let (drawn, stored) = (mean(&decoded), mean(&raw));
                    let mut raw = raw;
                    if (drawn - (255.0 - stored)).abs() < (drawn - stored).abs() {
                        raw.invert();
                    }
                    decoded = raw;
                }
            }
        }
        let gray = bits == 1 || space.contains("Gray") || matches!(decoded.color(), image::ColorType::L8 | image::ColorType::L16 | image::ColorType::La8 | image::ColorType::La16);
        let mut rgb = decoded.to_rgb8();
        let (w, h) = (rgb.width() as f64, rgb.height() as f64);
        let inv = invert(unit_to_page).ok_or_else(|| anyhow!("degenerate picture"))?;
        // Pixels per point, for the size of the letters in pixels.
        let corner = |u: f64, v: f64| apply(unit_to_page, u, v);
        let (o, r) = (corner(0.0, 0.0), corner(1.0, 0.0));
        let per_pt = w / ((r.0 - o.0).hypot(r.1 - o.1)).max(1e-6);
        let to_px = |(x, y): (f64, f64)| {
            let (u, v) = apply(&inv, x, y);
            (u * w, (1.0 - v) * h)
        };
        // Words taken out first, then the words that move up into the room
        // they left.
        for op in lines {
            if let ScanOp::Erase { quad, size } = op {
                erase_ink(&mut rgb, &quad.map(to_px), (0.35 * size * per_pt).max(2.0));
            }
        }
        // All the moving words are lifted before any is put down: a word
        // moved on lands where the next one was.
        let mut lifted = Vec::new();
        for op in lines {
            if let ScanOp::Shift { quad, size, by } = op {
                let (o, t) = (to_px(quad[0]), to_px((quad[0].0 + by.0, quad[0].1 + by.1)));
                let (dx, dy) = ((t.0 - o.0).round() as i64, (t.1 - o.1).round() as i64);
                lifted.push((dx, dy, erase_ink(&mut rgb, &quad.map(to_px), (0.35 * size * per_pt).max(2.0))));
            }
        }
        for (dx, dy, moved) in lifted {
            for (x, y, c) in moved {
                let (tx, ty) = (x as i64 + dx, y as i64 + dy);
                if tx < 0 || ty < 0 || tx >= rgb.width() as i64 || ty >= rgb.height() as i64 {
                    continue;
                }
                // Darker wins: the ink and its soft edges over the paper.
                let here = rgb.get_pixel(tx as u32, ty as u32);
                if luma(&c) < luma(&here.0) {
                    rgb.put_pixel(tx as u32, ty as u32, image::Rgb(c));
                }
            }
        }
        let mut dict = Dictionary::new();
        for key in [&b"Interpolate"[..], b"SMask", b"Intent"] {
            if let Ok(v) = old.dict.get(key) {
                dict.set(key.to_vec(), v.clone());
            }
        }
        let stream = if bits == 1 {
            bilevel_stream(dict, &image::DynamicImage::ImageRgb8(rgb).to_luma8())
        } else if gray {
            image_stream(dict, &image::DynamicImage::ImageLuma8(image::DynamicImage::ImageRgb8(rgb).to_luma8()), filter.contains("DCTDecode"))?
        } else {
            image_stream(dict, &image::DynamicImage::ImageRgb8(rgb), filter.contains("DCTDecode"))?
        };
        Ok(self.doc.add_object(stream))
    }

    /// The PDFium image object at `path` on a page, drawn as PDFium draws it
    /// (its decoding and colours applied), at its own size.
    fn processed_image(&self, page: usize, path: &[usize]) -> anyhow::Result<image::DynamicImage> {
        fn find(doc: &PdfDocument, obj: &PdfPageObject, rest: &[usize]) -> anyhow::Result<image::DynamicImage> {
            match rest.split_first() {
                None => Ok(obj.as_image_object().ok_or_else(|| anyhow!("not a picture"))?.get_processed_image(doc)?),
                Some((k, rest)) => {
                    let child = obj.as_x_object_form_object().ok_or_else(|| anyhow!("picture not found"))?.get(*k as PdfPageObjectIndex)?;
                    find(doc, &child, rest)
                }
            }
        }
        let p = crate::extract::read_only(self.pdoc.pages().get(page as PdfPageIndex)?);
        let obj = p.objects().get(path[0] as PdfPageObjectIndex)?;
        let img = find(self.pdoc, &obj, &path[1..])?;
        // Transparent pixels are paper.
        if img.color().has_alpha() {
            let mut rgb = image::RgbImage::new(img.width(), img.height());
            for (x, y, p) in img.to_rgba8().enumerate_pixels() {
                let a = p.0[3] as u32;
                let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
                rgb.put_pixel(x, y, image::Rgb([mix(p.0[0]), mix(p.0[1]), mix(p.0[2])]));
            }
            return Ok(image::DynamicImage::ImageRgb8(rgb));
        }
        Ok(img)
    }

    /// A header, footer or watermark: one line, placed, turned and faded.
    #[allow(clippy::too_many_arguments)]
    fn stamp(&mut self, plan: &mut PagePlan, a: &Analysis, text: &str, place: StampPlace, margin: f32, size: f32, color: [u8; 3], style: &NewTextStyle, angle: f32, opacity: f32, behind: bool) -> anyhow::Result<()> {
        let text = text.replace(['\n', '\r'], " ");
        if text.trim().is_empty() {
            return Ok(());
        }
        let (dw, dh) = (a.tf.width() as f64, a.tf.height() as f64);
        let (size, margin) = (size.max(1.0) as f64, margin.max(0.0) as f64);
        let parts = self.new_text_parts(plan.page, style, size, &text)?;
        let width: f64 = parts.iter().map(|p| p.2).sum();
        // The anchor (display points), and where the line starts from it.
        let (ax, ay, align) = match place {
            StampPlace::Header(al) => (0.0, margin + 0.8 * size, al),
            StampPlace::Footer(al) => (0.0, dh - margin, al),
            StampPlace::Center => (dw / 2.0, dh / 2.0, Align::Center),
        };
        let ax = match (place, align) {
            (StampPlace::Center, _) => ax,
            (_, Align::Center) => dw / 2.0,
            (_, Align::Right) => dw - margin,
            _ => margin,
        };
        let s0 = match align {
            Align::Center => -width / 2.0,
            Align::Right => -width,
            _ => 0.0,
        };
        // Watermarks sit with their middle on the anchor.
        let t0 = if place == StampPlace::Center { -0.35 * size } else { 0.0 };
        let th = (angle as f64).to_radians();
        let (u, v) = ((th.cos(), -th.sin()), (-th.sin(), -th.cos()));
        let user = |x: f64, y: f64| {
            let p = a.tf.to_user(x as f32, y as f32);
            (p.0 as f64, p.1 as f64)
        };
        let o = user(ax, ay);
        let r = user(ax + u.0, ay + u.1);
        let up = user(ax + v.0, ay + v.1);
        let m: Mat = [r.0 - o.0, r.1 - o.1, up.0 - o.0, up.1 - o.1, o.0, o.1];
        let mut runs = Vec::new();
        let mut s = s0;
        for (fb, pieces, adv, sz) in parts {
            let mut mk = m;
            mk[4] = o.0 + m[0] * s + m[2] * t0;
            mk[5] = o.1 + m[1] * s + m[3] * t0;
            s += adv;
            runs.push(SegRun { font: Some(RunFont::Fallback(fb)), size: sz, color: Some(color), tm: Some(mk), items: pieces.into_iter().map(Item::Piece).collect(), ..Default::default() });
        }
        let c = self.container(plan, &a.po, &[])?;
        let mut gs = String::new();
        if opacity < 0.999 {
            if self.pdfa1 {
                bail!("PDF/A-1 files cannot have see-through watermarks");
            }
            let v = opacity.clamp(0.0, 1.0);
            let id = self.doc.add_object(lopdf::dictionary! { "Type" => "ExtGState", "ca" => v, "CA" => v });
            let name = plan.containers[c].resource_name(&self.doc, b"ExtGState", id);
            gs = format!("{} gs ", write_name(&name));
        }
        plan.containers[c].stamps.push((behind, gs, Out::Block(Segment { prefix: String::new(), reset: false, runs, resume: String::new(), moved: false })));
        Ok(())
    }

    /// A story's text in each of its boxes: lines wrapped at each box's
    /// width, as many as fit its height, the rest in the next box.
    fn story_edits(&mut self, frames: &[Frame], text: &str, size: f32, color: [u8; 3], style: &NewTextStyle) -> anyhow::Result<Vec<TextEdit>> {
        let n = self.pdoc.pages().len() as usize;
        let mut boxes = Vec::new();
        for f in frames {
            if f.page >= n {
                bail!("page {} does not exist", f.page + 1);
            }
            let page = self.pdoc.pages().get(f.page as PdfPageIndex)?;
            let tf = crate::extract::PageTransform::new(&page);
            boxes.push((f.w as f64 * tf.width() as f64, f.h as f64 * tf.height() as f64));
        }
        let pt = size as f64;
        let pitch = 1.2 * pt;
        // Lines that fit a box: the first baseline is 0.8 em down, and
        // descenders need a quarter em below the last.
        let holds = |h: f64| if h < 1.05 * pt { 0 } else { ((h - 1.05 * pt) / pitch).floor() as usize + 1 };
        let caps: Vec<usize> = boxes.iter().map(|b| holds(b.1)).collect();
        let mut out: Vec<Vec<(String, bool)>> = vec![Vec::new(); frames.len()];
        // The first box from `k` with room (`out.len()` when none has).
        let room = |out: &[Vec<(String, bool)>], mut k: usize| {
            while k < out.len() && out[k].len() >= caps[k] {
                k += 1;
            }
            k
        };
        let mut over = 0usize;
        // Lines with whether they end inside their paragraph.
        let mut put = |out: &mut Vec<Vec<(String, bool)>>, line: String, inner: bool| {
            let k = room(out, 0);
            match out.get_mut(k) {
                Some(v) => v.push((line, inner)),
                None => over += 1,
            }
        };
        let page0 = frames.first().map(|f| f.page).unwrap_or(0);
        let width = |k: usize| boxes.get(k).or(boxes.last()).map(|b| b.0).unwrap_or(0.0);
        for para in text.split('\n') {
            let para = para.trim_end_matches('\r');
            if para.contains('\t') || para.trim().is_empty() {
                put(&mut out, para.to_string(), false);
                continue;
            }
            let mut line = String::new();
            for word in para.split_whitespace() {
                let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
                let w: f64 = self.new_text_parts(page0, style, pt, &candidate)?.iter().map(|p| p.2).sum();
                if w > width(room(&out, 0)) && !line.is_empty() {
                    put(&mut out, std::mem::take(&mut line), true);
                    line = word.to_string();
                } else {
                    line = candidate;
                }
            }
            put(&mut out, line, false);
        }
        if over > 0 {
            self.ctx.note(format!("{over} line{} of the text did not fit in its boxes: make them larger or link another box.", if over == 1 { "" } else { "s" }));
        }
        Ok(frames
            .iter()
            .zip(out)
            .filter(|(_, lines)| !lines.is_empty())
            .map(|(f, lines)| TextEdit::Insert {
                page: f.page,
                x: f.x,
                y: f.y,
                // Lines go on in their paragraph with a line separator.
                text: lines.iter().enumerate().map(|(i, (l, inner))| format!("{l}{}", if *inner { "\u{2028}" } else if i + 1 == lines.len() { "" } else { "\n" })).collect(),
                size,
                color,
                style: NewTextStyle { width: Some(f.w), ..style.clone() },
            })
            .collect())
    }

    /// New text in installed fonts: parts with their font, pieces, advance
    /// and size (small capitals make parts of their own).
    fn new_text_parts(&mut self, page: usize, style: &NewTextStyle, size: f64, text: &str) -> anyhow::Result<Vec<NewPart>> {
        let (family, serif, mono) = new_text_family(style);
        let mut chunks: Vec<(String, bool)> = Vec::new();
        for ch in text.chars() {
            let mut up = ch.to_uppercase();
            let (c, small) = match (style.small_caps && ch.is_lowercase(), up.next(), up.next()) {
                (true, Some(u), None) => (u, true),
                _ => (ch, false),
            };
            match chunks.last_mut() {
                Some((t, s)) if *s == small => t.push(c),
                _ => chunks.push((c.to_string(), small)),
            }
        }
        let mut out = Vec::new();
        for (t, small) in chunks {
            let (fb, _) = fallback_text(&mut self.ctx, page, None, &family, "", style.bold, style.italic, serif, mono, &t, None)?;
            let used = self.ctx.fallbacks[fb].family.clone();
            let generic = matches!(style.family.to_ascii_lowercase().as_str(), "" | "sans" | "sans-serif" | "serif" | "mono" | "monospace");
            if out.is_empty() && !generic && !used.eq_ignore_ascii_case(&family) {
                self.ctx.note(format!("Page {}: {family} is not installed; the new text uses {used}.", page + 1));
            }
            let pieces = self.featured_pieces(fb, &t, &style.features);
            let sz = if small { size * SMALL_CAPS as f64 } else { size };
            let adv = pieces_advance(&pieces, sz, 0.0, 0.0, 1.0);
            out.push((fb, pieces, adv, sz));
        }
        Ok(out)
    }

    /// Permanently removes what lies in `region` (page space) and covers it.
    fn redact(&mut self, plan: &mut PagePlan, a: &Analysis, region: [f64; 4], fill: [u8; 3]) -> anyhow::Result<()> {
        let containers: Vec<(ObjPath, Mat, Vec<usize>)> = a.po.containers.iter().map(|c| (c.path.clone(), c.to_page, c.images.clone())).collect();
        let mut partial = false;
        for (path, to_page, image_objs) in containers {
            let c = self.container(plan, &a.po, &path)?;
            // Text: the glyphs inside are replaced by their advance.
            let shows = plan.containers[c].scan.shows.clone();
            let has_text_inside = a.po.objs.iter().any(|o| o.container() == path && o.boxes.iter().zip(&o.seq).any(|(b, (_, g))| !g && inside_share(*b, region) > 0.3));
            if has_text_inside {
                plan.containers[c].check().context("the text here cannot be redacted safely")?;
            }
            for sh in shows {
                let mut opath = path.clone();
                opath.push(sh.object);
                let Some(o) = a.po.find(&opath) else { continue };
                let hits: Vec<usize> = o.seq.iter().enumerate().filter(|(i, (_, g))| !g && inside_share(o.boxes[*i], region) > 0.3).map(|(i, _)| i).collect();
                if hits.is_empty() {
                    continue;
                }
                let cp = &plan.containers[c];
                let op = &cp.scan.ops[sh.op];
                let (s0, e0) = (op.start, op.end);
                let replacement = match cp.fonts.get(&content::decode_name(&sh.font)).and_then(|m| m.code_len.map(|l| (m, l))) {
                    Some((meta, len)) => {
                        let real_index: Vec<usize> = o.seq.iter().enumerate().filter(|(_, (_, g))| !g).map(|(i, _)| i).collect();
                        let n_codes: usize = sh.parts.iter().map(|p| if let content::Arg::Str(b) = p { b.len() / len } else { 0 }).sum();
                        if n_codes == real_index.len() {
                            let mut toks = Vec::new();
                            let mut k = 0;
                            for p in &sh.parts {
                                match p {
                                    content::Arg::Num(n) => toks.push(Tok::Kern(*n)),
                                    content::Arg::Str(b) => {
                                        for code in split_codes(b, len) {
                                            let ci = real_index[k];
                                            k += 1;
                                            if hits.contains(&ci) {
                                                let em = if meta.has_widths {
                                                    *meta.widths.get(&fonts::code_value(&code)).unwrap_or(&meta.missing)
                                                } else {
                                                    let bx = o.boxes[ci];
                                                    (bx[2] - bx[0]) / (o.size as f64).max(0.1)
                                                };
                                                let ws = if code == [32] && len == 1 { sh.tw } else { 0.0 };
                                                let size = sh.size.abs().max(1e-6);
                                                toks.push(Tok::Kern(-(em * 1000.0 + (sh.tc + ws) * 1000.0 / size)));
                                            } else {
                                                toks.push(Tok::Code(code));
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            format!("{}{}", quote_prefix(&sh, true), tj_ops(&toks, sh.size, sh.rise))
                        } else {
                            partial = true;
                            neutralize(&sh)?
                        }
                    }
                    None => {
                        partial = true;
                        neutralize(&sh)?
                    }
                };
                plan.containers[c].splices.push((s0, e0, Out::Parts(vec![Part::Raw(replacement)])));
            }
            // Shapes mostly inside.
            let cp = &mut plan.containers[c];
            for paint in content::scan_paths(&cp.scan.ops, cp.matrix) {
                if paint.clip {
                    continue;
                }
                let hits: Vec<bool> = paint.subpaths.iter().map(|sp| inside_share(objects::transform_rect(&to_page, sp.2), region) > 0.5).collect();
                for (sp, hit) in paint.subpaths.iter().zip(&hits) {
                    if *hit {
                        cp.splices.push((sp.0, sp.1, Out::Parts(vec![Part::Raw(String::new())])));
                    }
                }
                if !hits.is_empty() && hits.iter().all(|h| *h) {
                    cp.splices.push((paint.paint.0, paint.paint.1, Out::Parts(vec![Part::Raw(String::new())])));
                }
            }
            // Pictures: the pixels inside are painted over.
            for (k, idx) in image_objs.iter().enumerate() {
                let mut ipath = path.clone();
                ipath.push(*idx);
                let Some(img) = a.po.images.iter().find(|i| i.path == ipath) else { continue };
                if inside_share(img.rect, region) <= 0.0 {
                    continue;
                }
                let cp = &plan.containers[c];
                let op_index = *cp.scan.image_ops.get(k).ok_or_else(|| anyhow!("a picture here cannot be redacted safely"))?;
                let op = cp.scan.ops[op_index].clone();
                if op.name == b"BI" {
                    // Inline image: removed entirely.
                    plan.containers[c].splices.push((op.start, op.end, Out::Parts(vec![Part::Raw(String::new())])));
                    partial = true;
                    continue;
                }
                let Some(content::Arg::Name(raw)) = op.args.first() else { continue };
                let name = content::decode_name(raw);
                let xid = plan.containers[c]
                    .resources
                    .get(b"XObject")
                    .ok()
                    .map(|o| deref(&self.doc, o))
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|d| d.get(&name).ok())
                    .and_then(|o| o.as_reference().ok())
                    .ok_or_else(|| anyhow!("a picture here cannot be redacted safely"))?;
                let new_id = self.redact_image(plan.page, &ipath, xid, &mul(&img.matrix, &img.to_page), region, fill)?;
                let cp = &mut plan.containers[c];
                let new_name = cp.resource_name(&self.doc, b"XObject", new_id);
                cp.splices.push((op.start, op.end, Out::Parts(vec![Part::Raw(format!("{} Do", write_name(&new_name)))])));
            }
        }
        // Annotations over the area.
        let page_id = plan.page_id;
        let annots = self.doc.get_dictionary(page_id)?.get(b"Annots").ok().map(|o| deref(&self.doc, o).clone());
        if let Some(Object::Array(list)) = annots {
            let keep: Vec<Object> = list
                .iter()
                .filter(|o| {
                    let r = deref(&self.doc, o).as_dict().ok().and_then(|d| d.get(b"Rect").ok()).and_then(|r| deref(&self.doc, r).as_array().ok()).map(|a| {
                        let v: Vec<f64> = a.iter().map(|x| fonts::obj_num(&self.doc, x).unwrap_or(0.0)).collect();
                        [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])]
                    });
                    !r.is_some_and(|r| r[0] < region[2] && r[2] > region[0] && r[1] < region[3] && r[3] > region[1])
                })
                .cloned()
                .collect();
            if keep.len() != list.len() {
                self.doc.get_dictionary_mut(page_id)?.set("Annots", Object::Array(keep));
            }
        }
        if partial {
            self.ctx.note(format!("Page {}: some text or pictures touching the redacted area were removed entirely.", plan.page + 1));
        }
        // The box itself.
        let c = self.container(plan, &a.po, &[])?;
        let [r, g, b] = fill;
        let cover = format!(
            "q {} {} {} rg {} {} {} {} re f Q\n",
            fmt(r as f64 / 255.0),
            fmt(g as f64 / 255.0),
            fmt(b as f64 / 255.0),
            fmt(region[0]),
            fmt(region[1]),
            fmt(region[2] - region[0]),
            fmt(region[3] - region[1])
        );
        plan.containers[c].appended.push(Out::Parts(vec![Part::Raw(cover)]));
        Ok(())
    }

    /// The PDFium image object at `path` on a page, decoded.
    fn decoded_image(&self, page: usize, path: &[usize]) -> anyhow::Result<image::DynamicImage> {
        fn find(obj: &PdfPageObject, rest: &[usize]) -> anyhow::Result<image::DynamicImage> {
            match rest.split_first() {
                None => Ok(obj.as_image_object().ok_or_else(|| anyhow!("not a picture"))?.get_raw_image()?),
                Some((k, rest)) => {
                    let child = obj.as_x_object_form_object().ok_or_else(|| anyhow!("picture not found"))?.get(*k as PdfPageObjectIndex)?;
                    find(&child, rest)
                }
            }
        }
        let p = self.pdoc.pages().get(page as PdfPageIndex)?;
        let obj = p.objects().get(path[0] as PdfPageObjectIndex)?;
        find(&obj, &path[1..])
    }

    /// A copy of image `xid` with the pixels inside `region` painted over.
    fn redact_image(&mut self, page: usize, path: &[usize], xid: ObjectId, unit_to_page: &Mat, region: [f64; 4], fill: [u8; 3]) -> anyhow::Result<ObjectId> {
        let decoded = self.decoded_image(page, path)?;
        let mut rgb = decoded.to_rgb8();
        let (w, h) = (rgb.width() as f64, rgb.height() as f64);
        let inv = invert(unit_to_page).ok_or_else(|| anyhow!("degenerate picture"))?;
        let corners = [(region[0], region[1]), (region[2], region[1]), (region[2], region[3]), (region[0], region[3])].map(|(x, y)| apply(&inv, x, y));
        let (u0, u1) = (corners.iter().map(|c| c.0).fold(f64::MAX, f64::min), corners.iter().map(|c| c.0).fold(f64::MIN, f64::max));
        let (v0, v1) = (corners.iter().map(|c| c.1).fold(f64::MAX, f64::min), corners.iter().map(|c| c.1).fold(f64::MIN, f64::max));
        let x0 = (u0.max(0.0) * w).floor() as u32;
        let x1 = ((u1.min(1.0) * w).ceil() as u32).min(rgb.width());
        let y0 = ((1.0 - v1.min(1.0)) * h).floor() as u32;
        let y1 = (((1.0 - v0.max(0.0)) * h).ceil() as u32).min(rgb.height());
        for y in y0..y1 {
            for x in x0..x1 {
                rgb.put_pixel(x, y, image::Rgb(fill));
            }
        }
        let old = self.doc.get_object(xid)?.as_stream()?.clone();
        let jpeg = old.dict.get(b"Filter").ok().map(|f| format!("{f:?}")).is_some_and(|f| f.contains("DCTDecode"));
        let mut dict = Dictionary::new();
        for key in [&b"Interpolate"[..], b"SMask", b"Intent"] {
            if let Ok(v) = old.dict.get(key) {
                dict.set(key.to_vec(), v.clone());
            }
        }
        Ok(self.doc.add_object(image_stream(dict, &image::DynamicImage::ImageRgb8(rgb), jpeg)?))
    }

    /// Changes a picture.
    fn image(&mut self, plan: &mut PagePlan, a: &Analysis, path: &[usize], change: &ImageChange) -> anyhow::Result<()> {
        let img = a.po.images.iter().find(|i| i.path == path).ok_or_else(|| anyhow!("picture not found"))?;
        let container_path = path[..path.len() - 1].to_vec();
        let info = a.po.container(&container_path).ok_or_else(|| anyhow!("picture not found"))?;
        let k = info.images.iter().position(|i| Some(i) == path.last()).ok_or_else(|| anyhow!("picture not found"))?;
        let c = self.container(plan, &a.po, &container_path)?;
        let op_index = *plan.containers[c].scan.image_ops.get(k).ok_or_else(|| anyhow!("could not find the picture in the content"))?;
        let op = plan.containers[c].scan.ops[op_index].clone();
        let original = String::from_utf8_lossy(&plan.containers[c].content[op.start..op.end]).into_owned();
        let m_page = mul(&img.matrix, &img.to_page);
        // Draws `what` with the unit square mapped by `target` (page space).
        let placed = |target: &Mat, what: &str| -> anyhow::Result<String> {
            let to_c = invert(&img.to_page).ok_or_else(|| anyhow!("degenerate matrix"))?;
            let m_c = mul(target, &to_c);
            let adj = mul(&m_c, &invert(&img.matrix).ok_or_else(|| anyhow!("degenerate picture"))?);
            Ok(format!("q {} cm {what} Q", fmt_mat(&adj)))
        };
        let text = match change {
            ImageChange::Delete => String::new(),
            ImageChange::Place { x, y, w, h } => {
                let target = display_box_to_page(&a.tf, [*x, *y, *w, *h]);
                placed(&rect_map(&m_page, img.rect, target), &original)?
            }
            ImageChange::Crop { left, top, right, bottom } => {
                let (l, t, r, b) = (left.clamp(0.0, 0.95) as f64, top.clamp(0.0, 0.95) as f64, right.clamp(0.0, 0.95) as f64, bottom.clamp(0.0, 0.95) as f64);
                if l + r >= 0.98 || t + b >= 0.98 {
                    bail!("that would crop the whole picture");
                }
                // The kept part, from the display back to the picture's own square.
                let (x0, y0, x1, y1) = disp_rect(&a.tf, img.rect);
                let (w, h) = (x1 - x0, y1 - y0);
                let keep = [x0 + l * w, y0 + t * h, x1 - r * w, y1 - b * h];
                let inv = invert(&m_page).ok_or_else(|| anyhow!("degenerate picture"))?;
                let corners: Vec<(f64, f64)> = [(keep[0], keep[1]), (keep[2], keep[1]), (keep[0], keep[3]), (keep[2], keep[3])]
                    .iter()
                    .map(|(x, y)| {
                        let u = a.tf.to_user(*x as f32, *y as f32);
                        apply(&inv, u.0 as f64, u.1 as f64)
                    })
                    .collect();
                let (u0, v0) = corners.iter().fold((f64::MAX, f64::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
                let (u1, v1) = corners.iter().fold((f64::MIN, f64::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
                format!("q {} {} {} {} re W n {original} Q", content::fmt(u0), content::fmt(v0), content::fmt(u1 - u0), content::fmt(v1 - v0))
            }
            ImageChange::Rotate { .. } | ImageChange::Flip { .. } => {
                // Three corners of the picture on the display, turned or
                // mirrored about its middle, then back to the page.
                let pts = [apply(&m_page, 0.0, 0.0), apply(&m_page, 1.0, 0.0), apply(&m_page, 0.0, 1.0)];
                let d: Vec<(f64, f64)> = pts.iter().map(|p| a.tf.point(p.0 as f32, p.1 as f32)).map(|(x, y)| (x as f64, y as f64)).collect();
                let (x0, y0, x1, y1) = disp_rect(&a.tf, img.rect);
                let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                let moved: Vec<(f64, f64)> = d
                    .iter()
                    .map(|(x, y)| {
                        let (dx, dy) = (x - cx, y - cy);
                        match change {
                            // Clockwise on the display (y down).
                            ImageChange::Rotate { quarters } => match quarters.rem_euclid(4) {
                                1 => (cx - dy, cy + dx),
                                2 => (cx - dx, cy - dy),
                                3 => (cx + dy, cy - dx),
                                _ => (*x, *y),
                            },
                            ImageChange::Flip { vertical: true } => (*x, cy - dy),
                            _ => (cx - dx, *y),
                        }
                    })
                    .collect();
                let q: Vec<(f64, f64)> = moved.iter().map(|(x, y)| a.tf.to_user(*x as f32, *y as f32)).map(|(x, y)| (x as f64, y as f64)).collect();
                let target = [q[1].0 - q[0].0, q[1].1 - q[0].1, q[2].0 - q[0].0, q[2].1 - q[0].1, q[0].0, q[0].1];
                placed(&target, &original)?
            }
            ImageChange::Opacity { value } => {
                if self.pdfa1 {
                    bail!("PDF/A-1 files cannot have see-through pictures");
                }
                let v = value.clamp(0.0, 1.0) as f64;
                let gs = self.doc.add_object(lopdf::dictionary! { "Type" => "ExtGState", "ca" => v as f32, "CA" => v as f32 });
                let name = plan.containers[c].resource_name(&self.doc, b"ExtGState", gs);
                format!("q {} gs {original} Q", write_name(&name))
            }
            ImageChange::Replace { file } => {
                let (id, (iw, ih)) = add_image_file(&mut self.doc, file, self.pdfa1)?;
                let name = plan.containers[c].resource_name(&self.doc, b"XObject", id);
                // Fit inside the old box, keeping the new picture's proportions.
                let (bw, bh) = (img.rect[2] - img.rect[0], img.rect[3] - img.rect[1]);
                let s = (bw / iw as f64).min(bh / ih as f64);
                let (nw, nh) = (iw as f64 * s, ih as f64 * s);
                let (cx, cy) = ((img.rect[0] + img.rect[2]) / 2.0, (img.rect[1] + img.rect[3]) / 2.0);
                let target = [nw, 0.0, 0.0, nh, cx - nw / 2.0, cy - nh / 2.0];
                placed(&target, &format!("{} Do", write_name(&name)))?
            }
        };
        plan.containers[c].splices.push((op.start, op.end, Out::Parts(vec![Part::Raw(text)])));
        Ok(())
    }

    /// Changes a drawn shape: its painting operator, colours and width, or
    /// where it is.
    fn shape(&mut self, plan: &mut PagePlan, a: &Analysis, path: &[usize], change: &ShapeChange) -> anyhow::Result<()> {
        let sh = a.po.shapes.iter().find(|s| s.path == path).ok_or_else(|| anyhow!("shape not found"))?;
        let container_path = path[..path.len() - 1].to_vec();
        let to_page = a.po.container(&container_path).map(|i| i.to_page).unwrap_or(IDENTITY);
        let c = self.container(plan, &a.po, &container_path)?;
        let cp = &plan.containers[c];
        // The painted path whose box is the shape's (PDFium's box takes the
        // line width in).
        let tol = 1.0 + sh.width as f64;
        let paint = content::scan_paths(&cp.scan.ops, cp.matrix)
            .into_iter()
            .filter(|p| p.op != b"n")
            .map(|p| {
                let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for sp in &p.subpaths {
                    let r = objects::transform_rect(&to_page, sp.2);
                    b = [b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[2]), b[3].max(r[3])];
                }
                let d = (0..4).map(|i| (b[i] - sh.rect[i]).abs()).fold(0.0, f64::max);
                (d, p)
            })
            .filter(|(d, _)| *d <= tol)
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .map(|(_, p)| p)
            .ok_or_else(|| anyhow!("the shape was not found in the page content"))?;
        let start = paint.subpaths.first().map(|s| s.0).unwrap_or(paint.paint.0);
        let body = String::from_utf8_lossy(&cp.content[start..paint.paint.0]).into_owned();
        let op = String::from_utf8_lossy(&paint.op).into_owned();
        let (filled, stroked) = (matches!(op.as_str(), "f" | "F" | "f*" | "B" | "B*" | "b" | "b*"), matches!(op.as_str(), "S" | "s" | "B" | "B*" | "b" | "b*"));
        let even_odd = op.ends_with('*');
        let closed = matches!(op.as_str(), "s" | "b" | "b*");
        // Page space → the space the path is drawn in.
        let to_local = invert(&mul(&paint.ctm, &to_page)).ok_or_else(|| anyhow!("degenerate shape"))?;
        let text = match change {
            ShapeChange::Delete => format!("{body}n"),
            ShapeChange::Move { dx, dy } => {
                if paint.clip {
                    bail!("this shape also clips other drawing and cannot be moved");
                }
                let (px, py) = display_to_page_vec(&a.tf, *dx as f64 * a.tf.width() as f64, *dy as f64 * a.tf.height() as f64);
                let (lx, ly) = (to_local[0] * px + to_local[2] * py, to_local[1] * px + to_local[3] * py);
                format!("q 1 0 0 1 {} {} cm {body}{op} Q", content::fmt(lx), content::fmt(ly))
            }
            ShapeChange::Style { fill, stroke, line_width } => {
                if paint.clip {
                    bail!("this shape also clips other drawing and cannot be restyled");
                }
                let fill_on = fill.map(|f| f.is_some()).unwrap_or(filled);
                let stroke_on = stroke.map(|s| s.is_some()).unwrap_or(stroked);
                let new_op = match (fill_on, stroke_on) {
                    (true, true) => match (closed, even_odd) {
                        (true, true) => "b*",
                        (true, false) => "b",
                        (false, true) => "B*",
                        (false, false) => "B",
                    },
                    (true, false) => if even_odd { "f*" } else { "f" },
                    (false, true) => if closed { "s" } else { "S" },
                    (false, false) => "n",
                };
                let mut set = String::new();
                if let Some(Some(c)) = fill {
                    set.push_str(&format!("{} {} {} rg ", content::fmt(c[0] as f64 / 255.0), content::fmt(c[1] as f64 / 255.0), content::fmt(c[2] as f64 / 255.0)));
                }
                if let Some(Some(c)) = stroke {
                    set.push_str(&format!("{} {} {} RG ", content::fmt(c[0] as f64 / 255.0), content::fmt(c[1] as f64 / 255.0), content::fmt(c[2] as f64 / 255.0)));
                }
                if let Some(w) = line_width {
                    // Points on the page → the path's own units.
                    let k = (to_local[0] * to_local[3] - to_local[1] * to_local[2]).abs().sqrt();
                    set.push_str(&format!("{} w ", content::fmt(*w as f64 * k)));
                }
                format!("q {set}{body}{new_op} Q")
            }
        };
        plan.containers[c].splices.push((start, paint.paint.1, Out::Parts(vec![Part::Raw(text)])));
        Ok(())
    }

    /// Draws a new shape in a box of the displayed page.
    #[allow(clippy::too_many_arguments)]
    fn insert_shape(&mut self, plan: &mut PagePlan, a: &Analysis, kind: ShapeKind, bx: [f32; 4], fill: Option<[u8; 3]>, stroke: Option<[u8; 3]>, line_width: f32) -> anyhow::Result<()> {
        let (dw, dh) = (a.tf.width() as f64, a.tf.height() as f64);
        let (x0, y0) = (bx[0] as f64 * dw, bx[1] as f64 * dh);
        let (x1, y1) = (x0 + bx[2] as f64 * dw, y0 + bx[3] as f64 * dh);
        let pt = |x: f64, y: f64| {
            let u = a.tf.to_user(x as f32, y as f32);
            format!("{} {}", content::fmt(u.0 as f64), content::fmt(u.1 as f64))
        };
        let lines = matches!(kind, ShapeKind::Line | ShapeKind::Arrow);
        let stroke = stroke.or(if lines || fill.is_none() { Some([0, 0, 0]) } else { None });
        let fill = if lines { None } else { fill };
        let rgb = |c: [u8; 3], op: &str| format!("{} {} {} {op} ", content::fmt(c[0] as f64 / 255.0), content::fmt(c[1] as f64 / 255.0), content::fmt(c[2] as f64 / 255.0));
        let mut out = String::from("q ");
        if let Some(c) = fill {
            out.push_str(&rgb(c, "rg"));
        }
        if let Some(c) = stroke {
            out.push_str(&rgb(c, "RG"));
            out.push_str(&format!("{} w 1 J 1 j ", content::fmt(line_width.max(0.1) as f64)));
        }
        let paint = match (fill.is_some(), stroke.is_some()) {
            (true, true) => "B",
            (true, false) => "f",
            _ => "S",
        };
        match kind {
            ShapeKind::Rectangle => out.push_str(&format!("{} m {} l {} l {} l h {paint}", pt(x0, y0), pt(x1, y0), pt(x1, y1), pt(x0, y1))),
            ShapeKind::Ellipse => {
                // Four Bézier quarters.
                let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0).abs() / 2.0, (y1 - y0).abs() / 2.0);
                let k = 0.552_284_75;
                out.push_str(&format!("{} m ", pt(cx + rx, cy)));
                out.push_str(&format!("{} {} {} c ", pt(cx + rx, cy + k * ry), pt(cx + k * rx, cy + ry), pt(cx, cy + ry)));
                out.push_str(&format!("{} {} {} c ", pt(cx - k * rx, cy + ry), pt(cx - rx, cy + k * ry), pt(cx - rx, cy)));
                out.push_str(&format!("{} {} {} c ", pt(cx - rx, cy - k * ry), pt(cx - k * rx, cy - ry), pt(cx, cy - ry)));
                out.push_str(&format!("{} {} {} c h {paint}", pt(cx + k * rx, cy - ry), pt(cx + rx, cy - k * ry), pt(cx + rx, cy)));
            }
            ShapeKind::Line | ShapeKind::Arrow => {
                out.push_str(&format!("{} m {} l S", pt(x0, y0), pt(x1, y1)));
                if kind == ShapeKind::Arrow {
                    // A head along the line, sized by its width (filled and
                    // outlined, so it is not taken for a letter drawn as a shape).
                    let (dx, dy) = (x1 - x0, y1 - y0);
                    let len = (dx * dx + dy * dy).sqrt().max(1e-6);
                    let (ux, uy) = (dx / len, dy / len);
                    let hl = (4.0 * line_width as f64 + 6.0).min(len * 0.5);
                    let hw = hl * 0.45;
                    let (bx_, by_) = (x1 - ux * hl, y1 - uy * hl);
                    let c = stroke.unwrap_or([0, 0, 0]);
                    out.push_str(&format!(" {}{} m {} l {} l h B", rgb(c, "rg"), pt(x1, y1), pt(bx_ - uy * hw, by_ + ux * hw), pt(bx_ + uy * hw, by_ - ux * hw)));
                }
            }
        }
        out.push_str(" Q\n");
        let c = self.container(plan, &a.po, &[])?;
        plan.containers[c].appended.push(Out::Parts(vec![Part::Raw(out)]));
        Ok(())
    }

    /// Adds a picture in a box of the displayed page.
    fn insert_image(&mut self, plan: &mut PagePlan, a: &Analysis, bx: [f32; 4], file: &Path) -> anyhow::Result<()> {
        let (id, _) = add_image_file(&mut self.doc, file, self.pdfa1)?;
        let c = self.container(plan, &a.po, &[])?;
        let name = plan.containers[c].resource_name(&self.doc, b"XObject", id);
        let (dw, dh) = (a.tf.width(), a.tf.height());
        // Upright as displayed: x along the display's right, y up the display.
        let o = a.tf.to_user(bx[0] * dw, (bx[1] + bx[3]) * dh);
        let r = a.tf.to_user((bx[0] + bx[2]) * dw, (bx[1] + bx[3]) * dh);
        let u = a.tf.to_user(bx[0] * dw, bx[1] * dh);
        let m: Mat = [(r.0 - o.0) as f64, (r.1 - o.1) as f64, (u.0 - o.0) as f64, (u.1 - o.1) as f64, o.0 as f64, o.1 as f64];
        plan.containers[c].appended.push(Out::Parts(vec![Part::Raw(format!("q {} cm {} Do Q\n", fmt_mat(&m), write_name(&name)))]));
        Ok(())
    }

    /// Removes the outline shapes of letters in a box and writes `text` there instead.
    #[allow(clippy::too_many_arguments)]
    fn outlined(&mut self, plan: &mut PagePlan, a: &Analysis, bx: [f32; 4], baseline: f32, text: &str, size: f32, color: [u8; 3], style: &NewTextStyle, fit: bool) -> anyhow::Result<()> {
        let (dw, dh) = (a.tf.width() as f64, a.tf.height() as f64);
        let size = size as f64;
        let margin = 0.15 * size;
        let (x0, y0) = (bx[0] as f64 * dw - margin, bx[1] as f64 * dh - margin);
        let (x1, y1) = ((bx[0] + bx[2]) as f64 * dw + margin, (bx[1] + bx[3]) as f64 * dh + margin);
        let inside = |r: [f64; 4]| {
            // `r` in page space: its corners on the display.
            let p = a.tf.point(r[0] as f32, r[1] as f32);
            let q = a.tf.point(r[2] as f32, r[3] as f32);
            let (l, t, rr, b) = (p.0.min(q.0) as f64, p.1.min(q.1) as f64, p.0.max(q.0) as f64, p.1.max(q.1) as f64);
            l >= x0 && rr <= x1 && t >= y0 && b <= y1
        };
        let containers: Vec<(ObjPath, Mat)> = a.po.containers.iter().map(|c| (c.path.clone(), c.to_page)).collect();
        let mut removed = 0;
        for (path, to_page) in containers {
            let Ok(c) = self.container(plan, &a.po, &path) else { continue };
            let cp = &mut plan.containers[c];
            for paint in content::scan_paths(&cp.scan.ops, cp.matrix) {
                if paint.clip {
                    continue;
                }
                let hits: Vec<bool> = paint.subpaths.iter().map(|sp| inside(objects::transform_rect(&to_page, sp.2))).collect();
                if !hits.iter().any(|h| *h) {
                    continue;
                }
                for (sp, hit) in paint.subpaths.iter().zip(&hits) {
                    if *hit {
                        cp.splices.push((sp.0, sp.1, Out::Parts(vec![Part::Raw(String::new())])));
                        removed += 1;
                    }
                }
                if hits.iter().all(|h| *h) {
                    cp.splices.push((paint.paint.0, paint.paint.1, Out::Parts(vec![Part::Raw(String::new())])));
                }
            }
        }
        if removed == 0 {
            bail!("the outlined letters were not found in the page content");
        }
        let max_width = fit.then_some(bx[2] as f64 * dw);
        self.draw_text(plan, a, bx[0] as f64 * dw, baseline as f64 * dh, text, size, color, style, max_width)
    }

    /// Redraws a run with new text and look; `spans` give parts of the text
    /// (char offsets) a look of their own on top of `change`.
    #[allow(clippy::too_many_arguments)]
    fn restyle(&mut self, plan: &mut PagePlan, a: &Analysis, objects: &[ObjPath], text: Option<&str>, change: &StyleChange, spans: &[StyledSpan], fit: bool) -> anyhow::Result<()> {
        let (c, shows) = self.shows_of(plan, a, objects)?;
        let page = plan.page;
        let first = plan.containers[c].scan.shows[shows[0]].clone();
        let r = a.run_of(&objects[0]).ok_or_else(|| anyhow!("text run not found"))?;
        let o = &a.po.objs[a.runs[r][0]];
        let text = text.map(str::to_string).unwrap_or_else(|| a.texts[r].clone());
        if text.trim().is_empty() {
            return self.delete(plan, a, objects);
        }
        if first.vertical {
            let font_change = change.family.is_some() || change.bold.is_some() || change.italic.is_some() || change.underline.is_some() || change.strike.is_some() || change.script.is_some() || change.letter_spacing.is_some() || change.scale.is_some();
            if font_change || !spans.is_empty() {
                bail!("vertical text can change its size and colour, not its font or decoration");
            }
            return self.replace_vertical(plan, a, objects, &text, fit, change.size.map(|s| s as f64), change.color);
        }
        let meta_info = plan.containers[c].fonts.get(&content::decode_name(&first.font)).map(|m| (m.family.clone(), m.bold, m.italic));
        let (family, font_bold, font_italic) = meta_info.unwrap_or_else(|| ("Arial".into(), o.bold_flag, o.italic_flag));
        // The run's look, changed: the font (its own, an installed face of
        // the family or another family), synthetic bold/slant, size, colour,
        // lines, raised or lowered text, spacing and scale.
        let base = compose::PStyle {
            font: first.font.clone(),
            forced: None,
            size: first.size,
            display_size: o.size as f64,
            color: o.color,
            stroke: o.fill_stroke,
            skew: o.skewed(),
            underline: false,
            strike: false,
            rise: 0.0,
            spacing: 0.0,
            scale: 1.0,
            obj: std::rc::Rc::new(o.clone()),
            show: shows[0],
            family,
            font_bold,
            font_italic,
            features: String::new(),
        };
        // Parts of the text with one look each.
        let n = text.chars().count();
        let mut per_char: Vec<StyleChange> = vec![change.clone(); n];
        for sp in spans {
            for c in per_char.iter_mut().take(sp.end.min(n)).skip(sp.start) {
                *c = c.merged(&sp.change);
            }
        }
        let mut chars: Vec<char> = text.chars().collect();
        small_caps(&mut chars, &mut per_char);
        let mut parts: Vec<(String, StyleChange)> = Vec::new();
        for (ch, c) in chars.iter().zip(per_char) {
            match parts.last_mut() {
                Some((t, last)) if *last == c => t.push(*ch),
                _ => parts.push((ch.to_string(), c)),
            }
        }
        let multi = parts.len() > 1;
        struct Part {
            st: compose::PStyle,
            fb: Option<usize>,
            pieces: Vec<Piece>,
            tc: Option<f64>,
            th: f64,
            adv: f64,
            change: StyleChange,
        }
        let mut drawn: Vec<Part> = Vec::new();
        for (t, ch) in parts {
            let st = self.derive_style(plan, &base, &ch, &t);
            let (fb, pieces) = match st.forced {
                Some(fb) => (Some(fb), self.featured_pieces(fb, &t, &st.features)),
                None => self.pieces_for(page, plan, c, &first, o, &t)?,
            };
            let tc = ch.letter_spacing.map(|l| l as f64 * st.size).or(multi.then_some(first.tc));
            let tw = if fb.is_some() { 0.0 } else { first.tw };
            let th = first.th * st.scale;
            let adv = pieces_advance(&pieces, st.size, tc.unwrap_or(first.tc), tw, th);
            drawn.push(Part { st, fb, pieces, tc, th, adv, change: ch });
        }
        let new_adv: f64 = drawn.iter().map(|p| p.adv).sum();
        let m = mul(&first.tm(), &first.ctm);
        let pobjs: Vec<&PObj> = shows.iter().filter_map(|k| a.po.find(&objects_path(&plan.containers[c], *k))).collect();
        let ext = pobjs.iter().map(|oo| objects::extent(o, oo)).fold(0.0f64, f64::max);
        let old_adv = ext / x_scale(&m).max(1e-9);
        // With fit, all parts are condensed alike.
        let f = fit_scale(fit, 1.0, old_adv, new_adv).unwrap_or(1.0);
        let shown_total = new_adv * f;
        let shift = anchor_shift(a, Some(r), &text, old_adv, shown_total);
        let stroked_before = o.fill_stroke || drawn.iter().any(|p| p.st.stroke);
        let mut runs = Vec::new();
        let mut x = 0.0;
        for p in drawn {
            let st = &p.st;
            let size = st.size;
            let mut tm = first.tm();
            if o.skewed() && !st.skew {
                // Undo a synthetic slant: make the vertical axis perpendicular again.
                let len_ab = (tm[0] * tm[0] + tm[1] * tm[1]).sqrt().max(1e-9);
                let len_cd = (tm[2] * tm[2] + tm[3] * tm[3]).sqrt();
                tm[2] = -tm[1] / len_ab * len_cd;
                tm[3] = tm[0] / len_ab * len_cd;
            }
            if st.skew && !o.skewed() {
                tm = mul(&[1.0, 0.0, 0.2126, 1.0, 0.0, 0.0], &tm);
            }
            let tz = if (f - 1.0).abs() > 1e-9 || multi { Some(p.th * f) } else { ((st.scale - 1.0).abs() > 1e-9).then_some(p.th) };
            let shown = p.adv * f;
            let tm = mul(&translate(shift + x, st.rise), &tm);
            let mut deco = Vec::new();
            if st.underline {
                deco.push(Deco { x0: 0.0, x1: shown, y: -0.12 * size - st.rise, thick: 0.055 * size, color: st.color });
            }
            if st.strike {
                deco.push(Deco { x0: 0.0, x1: shown, y: 0.28 * size, thick: 0.05 * size, color: st.color });
            }
            runs.push(SegRun {
                font: Some(p.fb.map(RunFont::Fallback).unwrap_or(RunFont::Res(first.font.clone()))),
                size,
                color: (multi || p.change.color.is_some() || st.stroke).then_some(st.color),
                stroke: st.stroke.then(|| 0.03 * size * x_scale(&tm)),
                render: ((o.fill_stroke || (multi && stroked_before)) && !st.stroke).then_some(0),
                tz,
                tc: p.tc,
                tm: Some(tm),
                items: p.pieces.into_iter().map(Item::Piece).collect(),
                base_rise: first.rise,
                deco,
                ..Default::default()
            });
            x += shown;
        }
        self.place_segment(plan, c, &shows, Segment { prefix: quote_prefix(&first, false), reset: false, runs, resume: resume(&first), moved: false })
    }

    /// Moves objects by `v` (page space), keeping their glyphs and spacing exactly.
    fn move_objects(&mut self, plan: &mut PagePlan, a: &Analysis, objects: &[ObjPath], v: (f64, f64)) -> anyhow::Result<()> {
        let (c, shows) = self.shows_of(plan, a, objects)?;
        let to_page = a.po.container(&plan.containers[c].path).map(|i| i.to_page).unwrap_or(IDENTITY);
        let inv = invert(&to_page).ok_or_else(|| anyhow!("degenerate form matrix"))?;
        let vc = apply_vec(&inv, v.0, v.1);
        let cp = &mut plan.containers[c];
        for k in shows {
            let sh = cp.scan.shows[k].clone();
            let inv_ctm = invert(&sh.ctm).ok_or_else(|| anyhow!("degenerate matrix"))?;
            let vt = apply_vec(&inv_ctm, vc.0, vc.1);
            let tm = mul(&sh.tm(), &translate(vt.0, vt.1));
            let run = SegRun { font: None, size: sh.size, tm: Some(tm), items: sh.raw_tokens().into_iter().map(Item::Tok).collect(), base_rise: sh.rise, ..Default::default() };
            let op = &cp.scan.ops[sh.op];
            cp.splices.push((op.start, op.end, Out::Seg(Segment { prefix: quote_prefix(&sh, false), reset: false, runs: vec![run], resume: resume(&sh), moved: true })));
        }
        Ok(())
    }

    /// Writes the lines of a laid-out paragraph in place of the old ones.
    fn place_wrapped(&mut self, plan: &mut PagePlan, w: &Wrapped) -> anyhow::Result<()> {
        let runs: Vec<SegRun> = w.lines.iter().flatten().cloned().collect();
        self.place_segment(plan, w.c, &w.shows, Segment { prefix: quote_prefix(&w.anchor, false), reset: true, runs, resume: resume(&w.anchor), moved: false })
    }

    /// The displayed-page vector of moving a laid-out line by `dy` (anchor text space).
    fn wrapped_shift(a: &Analysis, w: &Wrapped, dy: f64) -> ((f64, f64), f64) {
        let vc = apply_vec(&w.ma, 0.0, dy);
        let vp = apply_vec(&w.to_page, vc.0, vc.1);
        let d0 = a.tf.point(0.0, 0.0);
        let d1 = a.tf.point(vp.0 as f32, vp.1 as f32);
        (vp, (d1.1 - d0.1) as f64)
    }

    /// Rewrites a paragraph of vertical writing: the text is set down
    /// columns as long as the paragraph's longest, from its first column
    /// leftwards at the paragraph's column pitch, breaking where Japanese
    /// and Chinese typesetting allow (a closing mark or small kana does not
    /// start a column, an opening bracket does not end one). A `\n` starts a
    /// new column. With `fit` the text is set smaller when it would need more
    /// columns than the paragraph has.
    fn paragraph_vertical(&mut self, plan: &mut PagePlan, a: &Analysis, para: &objects::Para, text: &str, opt: &Wrap, touched: &mut HashSet<ObjPath>) -> anyhow::Result<()> {
        if !opt.spans.is_empty() || opt.format != ParagraphFormat::default() || opt.frame.is_some() {
            bail!("vertical text has one look per paragraph: change its size and colour (Restyle), not parts of it or its layout");
        }
        let page = plan.page;
        // The columns, right to left: their objects and first operators.
        let mut columns: Vec<Vec<ObjPath>> = Vec::new();
        for l in &para.lines {
            columns.push(a.lines[*l].runs.iter().flat_map(|r| a.run_paths(*r)).collect());
        }
        let all: Vec<ObjPath> = columns.iter().flatten().cloned().collect();
        let (c, shows) = self.shows_of(plan, a, &all)?;
        let mut heads = Vec::new();
        for col in &columns {
            let (_, s) = self.shows_of(plan, a, col)?;
            heads.push(plan.containers[c].scan.shows[s[0]].clone());
        }
        let first = heads[0].clone();
        if heads.iter().any(|h| h.ctm.iter().zip(&first.ctm).any(|(x, y)| (x - y).abs() > 1e-6) || !h.vertical) {
            bail!("the columns of this paragraph are not drawn alike; edit them one by one");
        }
        for p in &all {
            touched.insert(p.clone());
        }
        let o = a.po.find(&objects_path(&plan.containers[c], shows[0])).cloned().ok_or_else(|| anyhow!("text object not found"))?;
        let meta = plan.containers[c].fonts.get(&content::decode_name(&first.font)).cloned();
        let body: String = text.chars().filter(|c| *c != '\n').collect();
        if let Some(m) = meta.as_ref().filter(|m| m.embedded) {
            self.learn_for(&m.key.clone(), &body);
        }
        let vadv = meta.as_ref().map(|m| m.vadvance).unwrap_or(1.0);
        // The paragraph's own font when it has every letter, else an installed one set vertically.
        let own = meta.as_ref().is_some_and(|m| encode_in_font(&mut self.ctx, &self.doc, m, &body).is_some());
        let (fb, adv) = if own {
            (None, vadv)
        } else {
            let (family, base, bold, italic) = meta.as_ref().map(|m| (m.family.clone(), m.base.clone(), m.bold, m.italic)).unwrap_or_else(|| ("MS Gothic".into(), String::new(), o.bold_flag, o.italic_flag));
            let probe: String = body.chars().filter(|c| !c.is_whitespace()).collect();
            let (used, font) = fonts::fallback_font(&family, &base, bold, italic, o.serif, o.mono, &probe, None).ok_or_else(|| anyhow!("no installed font can show “{text}”"))?;
            self.ctx.note_substitution(page, if base.is_empty() { &family } else { &base }, &used);
            (Some(self.ctx.fallback_in(&used, font, true)), 1.0)
        };
        // Column geometry in the text space of the first column: its length
        // (the longest column's), the step to the next column, and where the
        // columns after the first start (level with the second column, as a
        // first column may be indented).
        let inv = invert(&first.tm()).ok_or_else(|| anyhow!("the text cannot be measured"))?;
        let at = |h: &content::Show| {
            let t = h.tm();
            apply(&inv, t[4], t[5])
        };
        let cell = vadv * first.size + first.tc;
        let longest = columns
            .iter()
            .map(|col| col.iter().filter_map(|p| a.po.find(p)).map(|o| o.text().chars().filter(|c| !c.is_whitespace()).count()).sum::<usize>())
            .max()
            .unwrap_or(1)
            .max(1);
        let length = longest as f64 * cell;
        let (step, top) = if heads.len() >= 2 {
            let p = at(&heads[1]);
            (p.0, p.1)
        } else {
            (-1.6 * first.size, 0.0)
        };
        let lay = |size: f64| -> Vec<String> {
            let per = ((length + 1e-6) / (adv * size + first.tc * size / first.size)).floor().max(1.0) as usize;
            vertical_columns(text, per)
        };
        let mut size = first.size;
        let mut cols = lay(size);
        if opt.fit && cols.len() > columns.len() {
            // Smaller letters, and columns closer together, until they fit.
            while cols.len() > columns.len() && size > 0.3 * first.size {
                size *= 0.97;
                cols = lay(size);
            }
        } else if cols.len() > columns.len() {
            self.ctx.note(format!("Page {}: the vertical paragraph now takes {} columns instead of {} and may overlap what is to its left.", page + 1, cols.len(), columns.len()));
        }
        let k = size / first.size;
        let font = fb.map(RunFont::Fallback).or_else(|| ((size - first.size).abs() > 1e-9).then(|| RunFont::Res(first.font.clone())));
        let mut runs = Vec::new();
        for (i, col) in cols.iter().enumerate() {
            let pieces = match (fb, meta.as_ref()) {
                (None, Some(m)) => encode_in_font(&mut self.ctx, &self.doc, m, col).ok_or_else(|| anyhow!("the font cannot show “{col}”"))?,
                (Some(f), _) => fonts::fallback_pieces(&mut self.ctx, f, col),
                (None, None) => bail!("the paragraph's font is not known"),
            };
            let (u, v) = if i == 0 { (0.0, 0.0) } else { (step * k * i as f64, top) };
            let tm = mul(&translate(u, v), &first.tm());
            runs.push(SegRun { font: if i == 0 { font.clone() } else { None }, size, tm: Some(tm), items: pieces.into_iter().map(Item::Piece).collect(), base_rise: first.rise, ..Default::default() });
        }
        if runs.is_empty() {
            return self.delete(plan, a, &all);
        }
        self.place_segment(plan, c, &shows, Segment { prefix: quote_prefix(&first, false), reset: false, runs, resume: resume(&first), moved: false })
    }

    fn paragraph(&mut self, plan: &mut PagePlan, a: &Analysis, objects: &[ObjPath], text: &str, opt: Wrap, touched: &mut HashSet<ObjPath>) -> anyhow::Result<()> {
        if objects.is_empty() {
            bail!("no text objects given");
        }
        let para = &a.para_of_objects(objects)?;
        if let Ok((c, shows)) = self.shows_of(plan, a, objects) {
            if shows.iter().any(|k| plan.containers[c].scan.shows[*k].vertical) {
                return self.paragraph_vertical(plan, a, para, text, &opt, touched);
            }
        }
        // A one-line paragraph (a heading) that gets longer wraps at the
        // width of the text column it is in, not at its own width.
        let mut opt = opt;
        if para.lines.len() == 1 && opt.frame.is_none() && opt.format.right.is_none() && !objects::first_strong_rtl(&para.text) && opt.format.align.unwrap_or(para.align) == Align::Left {
            let size = a.lines[para.lines[0]].size.max(1.0);
            let dw = a.tf.width() as f64;
            let column = a
                .paras
                .iter()
                .filter(|p| p.lines.len() >= 2 && (p.left - para.left).abs() <= 3.0 * size)
                .map(|p| p.right)
                .reduce(f64::max)
                .unwrap_or(dw - para.left);
            if column > para.right {
                opt.format.right = Some((column / dw) as f32);
            }
        }
        let mut w = self.layout_paragraph(plan, a, &a.lines, para, text, &opt)?;
        for r in &w.runs {
            for p in a.run_paths(*r) {
                touched.insert(p);
            }
        }
        let page = plan.page;

        // More lines than before: move the text below down, when there is room.
        if w.grown > 1e-6 * w.pitch.abs().max(1e-9) {
            let (vp, shift_d) = Self::wrapped_shift(a, &w, -w.grown);
            let pitch_d = Self::wrapped_shift(a, &w, -w.pitch).1.abs();
            let moved = if opt.push_down || opt.flow { self.text_below(a, para, &w.runs, shift_d.abs(), pitch_d.max(1.0)) } else { None };
            match moved {
                Some(below) => {
                    for r in below {
                        let paths = a.run_paths(r);
                        if paths.iter().any(|p| touched.contains(p)) {
                            continue;
                        }
                        for p in &paths {
                            touched.insert(p.clone());
                        }
                        self.move_objects(plan, a, &paths, vp)?;
                    }
                }
                None if opt.flow => {
                    self.flow(plan, a, para, &mut w, touched)?;
                }
                None => self.ctx.note(format!("Page {}: the paragraph is now longer and may overlap what follows it.", page + 1)),
            }
        } else if (opt.push_down || opt.flow) && w.grown < -0.3 * w.pitch.abs() {
            // Fewer lines: the text below in the column moves up to close
            // the gap (as far as the next picture or a wide gap).
            let (vp, _) = Self::wrapped_shift(a, &w, -w.grown);
            let pitch_d = Self::wrapped_shift(a, &w, -w.pitch).1.abs();
            for r in self.text_below(a, para, &w.runs, 0.0, pitch_d.max(1.0)).unwrap_or_default() {
                let paths = a.run_paths(r);
                if paths.iter().any(|p| touched.contains(p)) {
                    continue;
                }
                touched.extend(paths.iter().cloned());
                self.move_objects(plan, a, &paths, vp)?;
            }
        }
        self.place_wrapped(plan, &w)
    }

    /// Runs below a paragraph in its column that can move down by `shift`
    /// (display points), or `None` when there is no room.
    fn text_below(&self, a: &Analysis, para: &Para, own: &[usize], shift: f64, pitch: f64) -> Option<Vec<usize>> {
        let (cl, cr) = (para.left, para.right);
        let overlaps = |l: f64, r: f64| r.min(cr) - l.max(cl) > 0.3 * (r - l).max(1.0);
        let mut cands: Vec<usize> = (0..a.runs.len())
            .filter(|r| !own.contains(r) && a.geoms[*r].top >= para.bottom - 1.0 && overlaps(a.geoms[*r].left, a.geoms[*r].right))
            .collect();
        // Whole lines move: a bullet under a narrow heading takes its text along.
        for l in &a.lines {
            if l.runs.iter().any(|r| cands.contains(r)) {
                for r in &l.runs {
                    if !own.contains(r) && !cands.contains(r) {
                        cands.push(*r);
                    }
                }
            }
        }
        cands.sort_by(|x, y| a.geoms[*x].top.total_cmp(&a.geoms[*y].top));
        let obstacles: Vec<(f64, f64, f64, f64)> = a
            .po
            .obstacles
            .iter()
            .map(|r| {
                let p = a.tf.point(r[0] as f32, r[1] as f32);
                let q = a.tf.point(r[2] as f32, r[3] as f32);
                (p.0.min(q.0) as f64, p.1.min(q.1) as f64, p.0.max(q.0) as f64, p.1.max(q.1) as f64)
            })
            .filter(|o| overlaps(o.0, o.2) && o.1 >= para.bottom - 1.0 && (o.3 - o.1) < 0.9 * a.tf.height() as f64)
            .collect();
        let mut block = Vec::new();
        let mut bottom = para.bottom;
        let mut limit = a.tf.height() as f64 - 18.0;
        for r in cands {
            let g = &a.geoms[r];
            if let Some(ob) = obstacles.iter().filter(|o| o.1 >= bottom - 1.0 && o.1 < g.top).map(|o| o.1).reduce(f64::min) {
                limit = limit.min(ob);
                break;
            }
            if g.top - bottom > 3.0 * pitch {
                limit = limit.min(g.top);
                break;
            }
            block.push(r);
            bottom = bottom.max(g.bottom);
        }
        if let Some(ob) = obstacles.iter().filter(|o| o.1 >= bottom - 1.0).map(|o| o.1).reduce(f64::min) {
            limit = limit.min(ob);
        }
        (bottom + shift <= limit).then_some(block)
    }

    /// Embeds fonts, writes the new content streams, and returns the document.
    fn finish(mut self) -> anyhow::Result<(lopdf::Document, Base)> {
        // Fonts embedded by earlier edits are extended, not embedded again:
        // they are found among all the file's objects.
        if self.ctx.fallbacks.iter().any(|f| !f.glyphs.is_empty()) {
            if let Base::Partial(p) = &mut self.base {
                p.load_matching(&mut self.doc, b"/P2WFont", |d| d.has(b"P2WFont"));
            }
        }
        for i in 0..self.ctx.fallbacks.len() {
            if self.ctx.fallbacks[i].glyphs.is_empty() {
                continue;
            }
            fonts::embed_fallback(&mut self.doc, &mut self.ctx.fallbacks[i])?;
        }
        let pending = std::mem::take(&mut self.pending_aps);
        annots::write_pending(&mut self.doc, &self.ctx, pending)?;
        let additions = std::mem::take(&mut self.ctx.additions);
        fonts::apply_additions(&mut self.doc, &additions)?;
        let plans = std::mem::take(&mut self.plans);
        let tagged = tags::is_tagged(&self.doc);
        for mut plan in plans {
            if tagged {
                let known = tags::page_max_mcid(&mut self.doc, plan.page_id);
                for cp in plan.containers.iter_mut().filter(|c| c.path.is_empty()) {
                    cp.tagged = true;
                    let in_content = cp
                        .scan
                        .ops
                        .iter()
                        .filter(|o| o.name == b"BDC")
                        .filter_map(|o| content::marked_parts(&cp.content, o).1.as_deref().and_then(content::props_mcid))
                        .max()
                        .unwrap_or(-1);
                    cp.next_mcid = in_content.max(known) + 1;
                }
            }
            // Deepest content streams first: a changed form gets a new name in its parent.
            let mut order: Vec<usize> = (0..plan.containers.len()).collect();
            order.sort_by_key(|i| std::cmp::Reverse(plan.containers[*i].path.len()));
            for i in order {
                let changed = !plan.containers[i].splices.is_empty() || !plan.containers[i].appended.is_empty() || !plan.containers[i].stamps.is_empty();
                if !changed {
                    continue;
                }
                let content = self.render(&mut plan.containers[i])?;
                let cp = &plan.containers[i];
                if cp.path.is_empty() {
                    let mut stream = Stream::new(Dictionary::new(), content);
                    let _ = stream.compress();
                    let id = self.doc.add_object(stream);
                    let res = cp.res_dirty.then(|| cp.resources.clone());
                    let pd = self.doc.get_dictionary_mut(plan.page_id)?;
                    pd.set("Contents", id);
                    if let Some(res) = res {
                        pd.set("Resources", res);
                    }
                } else {
                    // A copy of the form XObject, used only here.
                    let xid = cp.xobject.ok_or_else(|| anyhow!("form without XObject"))?;
                    let mut dict = self.doc.get_object(xid)?.as_stream()?.dict.clone();
                    dict.remove(b"Filter");
                    dict.remove(b"DecodeParms");
                    dict.remove(b"Length");
                    if cp.res_dirty || dict.has(b"Resources") || !cp.resources.is_empty() {
                        dict.set("Resources", cp.resources.clone());
                    }
                    let mut stream = Stream::new(dict, content);
                    let _ = stream.compress();
                    let new_id = self.doc.add_object(stream);
                    let path = cp.path.clone();
                    let parent_path = path[..path.len() - 1].to_vec();
                    let parent = plan.containers.iter().position(|c| c.path == parent_path).ok_or_else(|| anyhow!("parent content not found"))?;
                    let rank = cp.rank;
                    let pc = &mut plan.containers[parent];
                    let name = pc.resource_name(&self.doc, b"XObject", new_id);
                    let op_index = *pc.scan.form_dos.get(rank).ok_or_else(|| anyhow!("form not found in content"))?;
                    let op = &pc.scan.ops[op_index];
                    let (s, e) = (op.start, op.end);
                    pc.splices.push((s, e, Out::Parts(vec![Part::Raw(format!("{} Do", write_name(&name)))])));
                }
            }
            for cp in plan.containers.iter().filter(|c| c.path.is_empty()) {
                for &(orig, new) in &cp.splits {
                    tags::add_split(&mut self.doc, plan.page_id, orig, new);
                }
                for &n in &cp.fresh {
                    tags::add_new(&mut self.doc, plan.page_id, n, "P");
                }
            }
        }
        Ok((self.doc, self.base))
    }

    fn font_name(&self, cp: &mut CPlan, f: &RunFont) -> anyhow::Result<Vec<u8>> {
        match f {
            RunFont::Res(n) => Ok(n.clone()),
            RunFont::Fallback(i) => {
                let id = self.ctx.fallbacks[*i].id.ok_or_else(|| anyhow!("font was not embedded"))?;
                Ok(cp.resource_name(&self.doc, b"Font", id))
            }
            RunFont::Obj(id) => Ok(cp.resource_name(&self.doc, b"Font", *id)),
        }
    }

    fn toks(&self, items: &[Item]) -> Vec<Tok> {
        let mut out = Vec::new();
        let mut rise = 0.0;
        for it in items {
            match it {
                Item::Tok(t) => out.push(t.clone()),
                Item::Piece(Piece::Gap(em)) => out.push(Tok::Kern(-em * 1000.0)),
                Item::Piece(Piece::Glyph { code, fb, em, adv, dx, dy, .. }) => {
                    let code = match fb {
                        Some(i) => {
                            let g = u16::from_be_bytes([code[0], code[1]]);
                            let n = self.ctx.fallbacks[*i].map.get(&g).copied().unwrap_or(0);
                            n.to_be_bytes().to_vec()
                        }
                        None => code.clone(),
                    };
                    if (dy - rise).abs() > 1e-6 {
                        out.push(Tok::Rise(*dy));
                        rise = *dy;
                    }
                    if dx.abs() > 1e-6 {
                        out.push(Tok::Kern(-dx * 1000.0));
                    }
                    out.push(Tok::Code(code));
                    let post = adv - dx - em;
                    if post.abs() > 1e-6 {
                        out.push(Tok::Kern(-post * 1000.0));
                    }
                }
            }
        }
        if rise.abs() > 1e-6 {
            out.push(Tok::Rise(0.0));
        }
        out
    }

    fn render_runs(&self, cp: &mut CPlan, seg: &Segment) -> anyhow::Result<String> {
        let mut s = String::new();
        if seg.reset {
            s.push_str("0 Tc 0 Tw 100 Tz 0 Ts ");
        }
        for run in &seg.runs {
            if let Some(tm) = &run.tm {
                s.push_str(&format!("{} Tm ", fmt_mat(tm)));
            }
            if let Some(f) = &run.font {
                let name = self.font_name(cp, f)?;
                s.push_str(&format!("{} {} Tf ", write_name(&name), fmt(run.size)));
            }
            if let Some([r, g, b]) = run.color {
                let (r, g, b) = (fmt(r as f64 / 255.0), fmt(g as f64 / 255.0), fmt(b as f64 / 255.0));
                s.push_str(&format!("{r} {g} {b} rg "));
                if run.stroke.is_some() {
                    s.push_str(&format!("{r} {g} {b} RG "));
                }
            }
            if let Some(w) = run.stroke {
                s.push_str(&format!("2 Tr {} w ", fmt(w)));
            } else if let Some(m) = run.render {
                s.push_str(&format!("{m} Tr "));
            }
            if let Some(tz) = run.tz {
                s.push_str(&format!("{} Tz ", fmt(tz * 100.0)));
            }
            if let Some(tc) = run.tc {
                s.push_str(&format!("{} Tc ", fmt(tc)));
            }
            if let Some(tw) = run.tw {
                s.push_str(&format!("{} Tw ", fmt(tw)));
            }
            s.push_str(&tj_ops(&self.toks(&run.items), run.size, run.base_rise));
            s.push(' ');
        }
        Ok(s)
    }

    fn render_out(&self, cp: &mut CPlan, out: &Out) -> anyhow::Result<String> {
        Ok(match out {
            Out::Parts(parts) => {
                let mut s = String::new();
                for p in parts {
                    match p {
                        Part::Raw(t) => s.push_str(t),
                        Part::Tf(f, size) => {
                            let name = self.font_name(cp, f)?;
                            s.push_str(&format!(" {} {} Tf ", write_name(&name), fmt(*size)));
                        }
                        Part::Tj(items, size, rise) => s.push_str(&tj_ops(&self.toks(items), *size, *rise)),
                    }
                }
                s
            }
            Out::Seg(seg) => {
                let body = self.render_runs(cp, seg)?;
                format!("{}ET q BT {body}ET {}Q {}", seg.prefix, render_deco(seg), seg.resume)
            }
            Out::Block(seg) => {
                let body = self.render_runs(cp, seg)?;
                format!("q BT {body}ET {}Q\n", render_deco(seg))
            }
        })
    }

    /// A segment drawn in its own text object while the replaced operator is
    /// inside marked-content sequences opened in the text object: they are
    /// closed before it and opened again for it and for the rest (with new
    /// marked-content ids, added to the structure element).
    fn render_seg_marked(&self, cp: &mut CPlan, o: &Out, marked: &[content::Marked], content: &[u8]) -> anyhow::Result<String> {
        let Out::Seg(seg) = o else { return self.render_out(cp, o) };
        let body = self.render_runs(cp, seg)?;
        let close = "EMC ".repeat(marked.len());
        let open = |cp: &mut CPlan| -> String {
            let mut s = String::new();
            for m in marked {
                let (tag, props) = content::marked_parts(content, &cp.scan.ops[m.op]);
                match props {
                    None => s.push_str(&format!("/{tag} BMC ")),
                    Some(p) if !p.starts_with("<<") => s.push_str(&format!("/{tag} {p} BDC ")),
                    Some(p) => {
                        let mcid = match m.mcid {
                            Some(orig) if cp.tagged => {
                                let n = cp.next_mcid;
                                cp.next_mcid += 1;
                                cp.splits.push((orig, n));
                                Some(n)
                            }
                            _ => None,
                        };
                        s.push_str(&format!("/{tag} {} BDC ", content::props_with(&p, mcid)));
                    }
                }
            }
            s
        };
        let first = open(cp);
        let rest = open(cp);
        let deco = render_deco(seg);
        let deco = if cp.tagged && !deco.is_empty() { format!("/Artifact BMC {deco}EMC ") } else { deco };
        Ok(format!("{}{close}ET q BT {first}{body}{close}ET {deco}Q {} {rest}", seg.prefix, seg.resume))
    }

    fn render(&self, cp: &mut CPlan) -> anyhow::Result<Vec<u8>> {
        let mut splices = std::mem::take(&mut cp.splices);
        // Changed text inside marked content that gives its text with
        // /ActualText: that text is no longer true, so it goes.
        let show_at: HashMap<usize, usize> = cp.scan.shows.iter().enumerate().map(|(k, sh)| (cp.scan.ops[sh.op].start, k)).collect();
        let mut fixed: HashSet<usize> = HashSet::new();
        let mut extra = Vec::new();
        for (start, _, o) in &splices {
            let Some(&k) = show_at.get(start) else { continue };
            if matches!(o, Out::Seg(seg) if seg.moved) {
                continue;
            }
            for m in &cp.scan.shows[k].marked {
                if m.actual_text && fixed.insert(m.op) {
                    let op = &cp.scan.ops[m.op];
                    let (tag, props) = content::marked_parts(&cp.content, op);
                    if let Some(p) = props.filter(|p| p.starts_with("<<")) {
                        extra.push((op.start, op.end, Out::Parts(vec![Part::Raw(format!("/{tag} {} BDC", content::props_with(&p, m.mcid)))])));
                    }
                }
            }
        }
        splices.extend(extra);
        splices.sort_by_key(|s| s.0);
        let appended = std::mem::take(&mut cp.appended);
        let stamps = std::mem::take(&mut cp.stamps);
        let mut out: Vec<u8> = Vec::with_capacity(cp.content.len() + 256);
        // Marks behind the page come first, each in its own graphics state.
        let mut front = Vec::new();
        for (behind, gs, o) in &stamps {
            let text = self.render_out(cp, o)?;
            let mark = format!("/Artifact <</Type /Pagination>> BDC q {gs}{text}Q EMC\n");
            if *behind {
                out.extend_from_slice(mark.as_bytes());
            } else {
                front.push(mark);
            }
        }
        let wrap = !appended.is_empty() || !front.is_empty();
        let k = if wrap { 1 + (-cp.scan.min_depth).max(0) } else { 0 };
        for _ in 0..k {
            out.extend_from_slice(b"q\n");
        }
        let mut pos = 0;
        let content = std::mem::take(&mut cp.content);
        for (start, end, o) in &splices {
            if *start < pos {
                bail!("overlapping edits");
            }
            out.extend_from_slice(&content[pos..*start]);
            let marked: Vec<content::Marked> = match (o, show_at.get(start)) {
                (Out::Seg(_), Some(&k)) => cp.scan.shows[k].marked.iter().filter(|m| m.in_text).cloned().collect(),
                _ => Vec::new(),
            };
            let text = if marked.is_empty() { self.render_out(cp, o)? } else { self.render_seg_marked(cp, o, &marked, &content)? };
            if !text.is_empty() {
                // Operators written right after another token need a separator.
                out.push(b' ');
                out.extend_from_slice(text.as_bytes());
                out.push(b' ');
            }
            pos = *end;
        }
        out.extend_from_slice(&content[pos..]);
        if wrap {
            out.push(b'\n');
            for _ in 0..(k + cp.scan.end_depth).max(0) {
                out.extend_from_slice(b"Q\n");
            }
            for o in &appended {
                let text = self.render_out(cp, o)?;
                // Tagged pages: new text is a paragraph of the structure,
                // boxes and pictures are artifacts.
                let text = match o {
                    _ if !cp.tagged => text,
                    Out::Block(seg) => {
                        let n = cp.next_mcid;
                        cp.next_mcid += 1;
                        cp.fresh.push(n);
                        let body = self.render_runs(cp, seg)?;
                        let deco = render_deco(seg);
                        let deco = if deco.is_empty() { String::new() } else { format!("/Artifact BMC q {deco}Q EMC\n") };
                        format!("/P <</MCID {n}>> BDC q BT {body}ET Q EMC\n{deco}")
                    }
                    _ => format!("/Artifact BMC {text} EMC\n"),
                };
                out.extend_from_slice(text.as_bytes());
            }
            for mark in &front {
                out.extend_from_slice(mark.as_bytes());
            }
        }
        cp.content = content;
        Ok(out)
    }
}

/// Underlines and strike-through lines of a segment's runs, as filled shapes
/// (drawn where the text was drawn, after it).
fn render_deco(seg: &Segment) -> String {
    let mut s = String::new();
    for run in &seg.runs {
        let Some(tm) = run.tm else { continue };
        for d in &run.deco {
            let h = d.thick / 2.0;
            let pts = [(d.x0, d.y - h), (d.x1, d.y - h), (d.x1, d.y + h), (d.x0, d.y + h)].map(|(x, y)| apply(&tm, x, y));
            let [r, g, b] = d.color;
            s.push_str(&format!(
                "q {} {} {} rg {} {} m {} {} l {} {} l {} {} l h f Q ",
                fmt(r as f64 / 255.0),
                fmt(g as f64 / 255.0),
                fmt(b as f64 / 255.0),
                fmt(pts[0].0),
                fmt(pts[0].1),
                fmt(pts[1].0),
                fmt(pts[1].1),
                fmt(pts[2].0),
                fmt(pts[2].1),
                fmt(pts[3].0),
                fmt(pts[3].1)
            ));
        }
    }
    s
}

/// How far a redrawn run moves along its baseline (text space) so that it
/// stays anchored like the original: right-to-left text keeps its right
/// end, a centred line its centre, anything else its start.
fn anchor_shift(a: &Analysis, run: Option<usize>, text: &str, old: f64, new: f64) -> f64 {
    if objects::first_strong_rtl(text) {
        return old - new;
    }
    let Some(r) = run else { return 0.0 };
    let g = &a.geoms[r];
    let alone = a.lines.iter().find(|l| l.runs.contains(&r)).is_some_and(|l| l.runs.len() == 1);
    let page_w = a.tf.width() as f64;
    let centred = alone && ((g.left + g.right) / 2.0 - page_w / 2.0).abs() < 0.015 * page_w && g.right - g.left < 0.9 * page_w;
    if centred {
        (old - new) / 2.0
    } else {
        0.0
    }
}

/// Display order of the words of a line (Unicode bidi rule L2 on word
/// levels): `dirs` gives each word's direction (`Some(true)` right to left,
/// `None` for numbers and punctuation).
fn visual_order_of(dirs: &[Option<bool>], rtl_para: bool) -> Vec<usize> {
    let base = if rtl_para { 1u8 } else { 0 };
    let strong = |d: bool| if d { 1 } else if base == 1 { 2 } else { 0 };
    let levels: Vec<u8> = (0..dirs.len())
        .map(|i| match dirs[i] {
            Some(d) => strong(d),
            None => {
                let prev = dirs[..i].iter().rev().flatten().next();
                let next = dirs[i + 1..].iter().flatten().next();
                match (prev, next) {
                    (Some(a), Some(b)) if a == b => strong(*a),
                    _ => base,
                }
            }
        })
        .collect();
    let mut order: Vec<usize> = (0..dirs.len()).collect();
    let max = levels.iter().copied().max().unwrap_or(0);
    let lowest_odd = levels.iter().copied().filter(|l| l % 2 == 1).min().unwrap_or(max + 1);
    let mut lvl = max;
    while lvl >= lowest_odd && lvl > 0 {
        let mut i = 0;
        while i < order.len() {
            if levels[order[i]] >= lvl {
                let mut j = i;
                while j < order.len() && levels[order[j]] >= lvl {
                    j += 1;
                }
                order[i..j].reverse();
                i = j;
            } else {
                i += 1;
            }
        }
        lvl -= 1;
    }
    order
}

/// `m` (unit square → page) changed so that its bounds `from` become `to`.
fn rect_map(m: &Mat, from: [f64; 4], to: [f64; 4]) -> Mat {
    let sx = (to[2] - to[0]) / (from[2] - from[0]).max(1e-9);
    let sy = (to[3] - to[1]) / (from[3] - from[1]).max(1e-9);
    let a: Mat = [sx, 0.0, 0.0, sy, to[0] - from[0] * sx, to[1] - from[1] * sy];
    mul(m, &a)
}

/// How wide new text is drawn ([`Session::turned_runs`]).
#[derive(Clone, Copy, Debug)]
enum Fit {
    Natural,
    Exactly(f64),
}

/// Whether `p` is inside the convex quadrilateral `q` (corners in order).
fn in_quad(q: &[(f64, f64); 4], p: (f64, f64)) -> bool {
    let mut sign = 0.0f64;
    for i in 0..4 {
        let (a, b) = (q[i], q[(i + 1) % 4]);
        let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
        if cross.abs() < 1e-12 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// Takes the ink inside the quadrilateral `quad` (pixels) out of a scan:
/// pixels clearly darker than the paper around it (a band `ring` pixels
/// wide), and the pixel next to each, become the paper's colour. The paper
/// inside, and everything outside, stays as it was. Returns the pixels
/// taken out, with their colours as they were.
pub(crate) fn erase_ink(img: &mut image::RgbImage, quad: &[(f64, f64); 4], ring: f64) -> Vec<(u32, u32, [u8; 3])> {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let mut taken = Vec::new();
    if w == 0 || h == 0 {
        return taken;
    }
    let lum = |p: &image::Rgb<u8>| (0.299 * p.0[0] as f64 + 0.587 * p.0[1] as f64 + 0.114 * p.0[2] as f64) as u8;
    let xs = quad.map(|p| p.0);
    let ys = quad.map(|p| p.1);
    let (qx0, qx1) = (xs.iter().copied().fold(f64::MAX, f64::min), xs.iter().copied().fold(f64::MIN, f64::max));
    let (qy0, qy1) = (ys.iter().copied().fold(f64::MAX, f64::min), ys.iter().copied().fold(f64::MIN, f64::max));
    let clamp_x = |v: f64| (v.floor() as i64).clamp(0, w);
    let clamp_y = |v: f64| (v.floor() as i64).clamp(0, h);
    let (x0, x1, y0, y1) = (clamp_x(qx0), clamp_x(qx1.ceil()), clamp_y(qy0), clamp_y(qy1.ceil()));
    if x0 >= x1 || y0 >= y1 {
        return taken;
    }
    let (rx0, rx1, ry0, ry1) = (clamp_x(qx0 - ring), clamp_x((qx1 + ring).ceil()), clamp_y(qy0 - ring), clamp_y((qy1 + ring).ceil()));
    let inside = |x: i64, y: i64| in_quad(quad, (x as f64 + 0.5, y as f64 + 0.5));
    // The paper: the lighter part of the band round the line.
    let mut band: Vec<(u8, [u8; 3])> = Vec::new();
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            if !inside(x, y) {
                let p = img.get_pixel(x as u32, y as u32);
                band.push((lum(p), p.0));
            }
        }
    }
    let mut lums: Vec<u8> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| inside(x, y)).map(|(x, y)| lum(img.get_pixel(x as u32, y as u32))).collect();
    if lums.is_empty() {
        return taken;
    }
    if band.is_empty() {
        band = lums.iter().map(|&l| (l, [l, l, l])).collect();
    }
    band.sort_by_key(|b| b.0);
    let paper_lum = band[band.len() * 3 / 4].0 as f64;
    let light: Vec<&(u8, [u8; 3])> = band.iter().filter(|b| b.0 as f64 >= paper_lum - 12.0).collect();
    let mut paper = [0u8; 3];
    for (c, out) in paper.iter_mut().enumerate() {
        let mut v: Vec<u8> = light.iter().map(|b| b.1[c]).collect();
        v.sort_unstable();
        *out = v[v.len() / 2];
    }
    lums.sort_unstable();
    let ink_lum = lums[lums.len() / 20] as f64;
    if paper_lum - ink_lum < 30.0 {
        return taken;
    }
    // Ink, with its soft edges, and the pixel round each.
    let limit = paper_lum - (0.12 * (paper_lum - ink_lum)).max(8.0);
    // The faint marks reach a JPEG block past the letters, also outside the
    // line's box: the box looked at grows by that much.
    // Up and down also by `ring`, for the parts of letters that reach out
    // of the box (a superscript, an accent).
    let reach = ring.ceil() as i64;
    let (x0, x1, y0, y1) = ((x0 - 8).max(0), (x1 + 8).min(w), (y0 - 8 - reach).max(0), (y1 + 8 + reach).min(h));
    let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut ink = vec![false; bw * bh];
    // Pixels outside the box that count as in it: ink joined to the ink
    // inside, over or under it (not beside it: an underline or a letter of
    // the next word stays).
    let mut joined = vec![false; bw * bh];
    let mut todo = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            if inside(x, y) && (lum(img.get_pixel(x as u32, y as u32)) as f64) < limit {
                ink[(y - y0) as usize * bw + (x - x0) as usize] = true;
                todo.push((x, y));
            }
        }
    }
    while let Some((x, y)) = todo.pop() {
        for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx < x0 || ny < y0 || nx >= x1 || ny >= y1 || (nx as f64) < qx0 || (nx as f64) >= qx1 {
                continue;
            }
            let i = (ny - y0) as usize * bw + (nx - x0) as usize;
            if ink[i] || inside(nx, ny) || (lum(img.get_pixel(nx as u32, ny as u32)) as f64) >= limit {
                continue;
            }
            ink[i] = true;
            joined[i] = true;
            todo.push((nx, ny));
        }
    }
    // Also the faint marks a scan's compression leaves round letters:
    // pixels a little darker than the paper close to the ink, and, in the
    // JPEG block of a letter (8 pixels), any shade darker than the paper.
    let paper_min = paper_lum - 6.0;
    let mut ink_sum = vec![0u32; (bw + 1) * (bh + 1)];
    for y in 0..bh {
        let mut row = 0;
        for x in 0..bw {
            row += ink[y * bw + x] as u32;
            ink_sum[(y + 1) * (bw + 1) + x + 1] = ink_sum[y * (bw + 1) + x + 1] + row;
        }
    }
    let near = |x: usize, y: usize, d: usize| {
        let (xa, xb, ya, yb) = (x.saturating_sub(d), (x + d + 1).min(bw), y.saturating_sub(d), (y + d + 1).min(bh));
        ink_sum[yb * (bw + 1) + xb] + ink_sum[ya * (bw + 1) + xa] > ink_sum[ya * (bw + 1) + xb] + ink_sum[yb * (bw + 1) + xa]
    };
    let mut erase = vec![false; bw * bh];
    for y in 0..bh {
        for x in 0..bw {
            let (px, py) = (x as i64 + x0, y as i64 + y0);
            let l = lum(img.get_pixel(px as u32, py as u32)) as f64;
            erase[y * bw + x] = if inside(px, py) || joined[y * bw + x] {
                near(x, y, 1) || (l < paper_min && near(x, y, 3)) || (l < paper_lum - 1.5 && near(x, y, 8))
            } else {
                // Outside: only shades too light to be ink.
                l >= limit && l < paper_lum - 1.5 && near(x, y, 8)
            };
        }
    }
    // Each erased pixel takes the colour of the paper near it (the pixels
    // round it that are not erased and not ink): the paper's grain, shading
    // and the scanner's noise go on under the old letters. Sums over a
    // window, from running totals.
    let r = (ring / 2.0).clamp(3.0, 12.0) as i64;
    let (ex0, ex1, ey0, ey1) = ((x0 - r).max(0), (x1 + r).min(w), (y0 - r).max(0), (y1 + r).min(h));
    let (ew, eh) = ((ex1 - ex0) as usize, (ey1 - ey0) as usize);
    let mut sums = vec![[0u64; 4]; (ew + 1) * (eh + 1)];
    for y in 0..eh {
        let mut row = [0u64; 4];
        for x in 0..ew {
            let (px, py) = (x as i64 + ex0, y as i64 + ey0);
            let in_box = px >= x0 && px < x1 && py >= y0 && py < y1;
            let skip = in_box && {
                let k = (py - y0) as usize * bw + (px - x0) as usize;
                erase[k] || ink[k]
            };
            let p = img.get_pixel(px as u32, py as u32);
            if !skip && (lum(p) as f64) >= paper_min {
                row[0] += p.0[0] as u64;
                row[1] += p.0[1] as u64;
                row[2] += p.0[2] as u64;
                row[3] += 1;
            }
            let above = sums[y * (ew + 1) + x + 1];
            sums[(y + 1) * (ew + 1) + x + 1] = [above[0] + row[0], above[1] + row[1], above[2] + row[2], above[3] + row[3]];
        }
    }
    let total = |xa: i64, ya: i64, xb: i64, yb: i64| {
        let (xa, xb) = ((xa.max(ex0) - ex0) as usize, (xb.min(ex1) - ex0) as usize);
        let (ya, yb) = ((ya.max(ey0) - ey0) as usize, (yb.min(ey1) - ey0) as usize);
        let at = |x: usize, y: usize| sums[y * (ew + 1) + x];
        let (a, b, c, d) = (at(xb, yb), at(xa, yb), at(xb, ya), at(xa, ya));
        [0, 1, 2, 3].map(|i| a[i] + d[i] - b[i] - c[i])
    };
    for y in 0..bh {
        for x in 0..bw {
            if !erase[y * bw + x] {
                continue;
            }
            let (px, py) = (x as i64 + x0, y as i64 + y0);
            let mut colour = paper;
            // The nearest window with enough paper in it.
            for k in [r, 2 * r, 4 * r] {
                let t = total(px - k, py - k, px + k + 1, py + k + 1);
                if t[3] >= 6 {
                    colour = [0, 1, 2].map(|i| (t[i] / t[3]) as u8);
                    break;
                }
            }
            taken.push((px as u32, py as u32, img.get_pixel(px as u32, py as u32).0));
            img.put_pixel(px as u32, py as u32, image::Rgb(colour));
        }
    }
    taken
}

/// A colour's luminance.
fn luma(c: &[u8; 3]) -> f64 {
    0.299 * c[0] as f64 + 0.587 * c[1] as f64 + 0.114 * c[2] as f64
}

/// The invisible text (an OCR layer), and the visible text too if
/// `visible`, whose letters are mostly inside `quad` (displayed page,
/// points).
fn text_inside(a: &Analysis, quad: &[(f64, f64); 4], visible: bool) -> Vec<ObjPath> {
    a.po.objs
        .iter()
        .filter(|o| (o.invisible || visible) && !o.boxes.is_empty())
        .filter(|o| {
            let (k, inside) = o.boxes.iter().fold((0, 0), |(k, i), b| {
                let c = a.tf.point(((b[0] + b[2]) / 2.0) as f32, ((b[1] + b[3]) / 2.0) as f32);
                (k + 1, i + in_quad(quad, (c.0 as f64, c.1 as f64)) as usize)
            });
            inside * 2 > k
        })
        .map(|o| o.path.clone())
        .collect()
}

/// A black-and-white picture (1 bit per pixel, 0 black), compressed.
fn bilevel_stream(mut dict: Dictionary, img: &image::GrayImage) -> Stream {
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Image".to_vec()));
    dict.set("Width", img.width() as i64);
    dict.set("Height", img.height() as i64);
    dict.set("BitsPerComponent", 1i64);
    dict.set("ColorSpace", Object::Name(b"DeviceGray".to_vec()));
    let row = (img.width() as usize).div_ceil(8);
    let mut bits = vec![0u8; row * img.height() as usize];
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[0] >= 128 {
            bits[y as usize * row + x as usize / 8] |= 0x80 >> (x % 8);
        }
    }
    let mut s = Stream::new(dict, bits);
    let _ = s.compress();
    s
}

/// An image XObject for `img` (JPEG or Flate-compressed samples, alpha as a soft mask).
fn image_stream(mut dict: Dictionary, img: &image::DynamicImage, jpeg: bool) -> anyhow::Result<Stream> {
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Image".to_vec()));
    dict.set("Width", img.width() as i64);
    dict.set("Height", img.height() as i64);
    dict.set("BitsPerComponent", 8i64);
    let gray = matches!(img.color(), image::ColorType::L8 | image::ColorType::L16 | image::ColorType::La8 | image::ColorType::La16);
    dict.set("ColorSpace", Object::Name(if gray { b"DeviceGray".to_vec() } else { b"DeviceRGB".to_vec() }));
    if jpeg {
        let mut out = Vec::new();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
        if gray {
            img.to_luma8().write_with_encoder(enc)?;
        } else {
            img.to_rgb8().write_with_encoder(enc)?;
        }
        dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
        return Ok(Stream::new(dict, out).with_compression(false));
    }
    let samples = if gray { img.to_luma8().into_raw() } else { img.to_rgb8().into_raw() };
    let mut s = Stream::new(dict, samples);
    let _ = s.compress();
    Ok(s)
}

/// Adds an image file to the document as an image XObject; returns it and its size in pixels.
fn add_image_file(doc: &mut lopdf::Document, file: &Path, flatten: bool) -> anyhow::Result<(ObjectId, (u32, u32))> {
    let (mut stream, mask, size) = load_image_file(file, flatten)?;
    if let Some(mask) = mask {
        let mid = doc.add_object(mask);
        stream.dict.set("SMask", mid);
    }
    Ok((doc.add_object(stream), size))
}

/// An image file as an image XObject (and its soft mask), and its size in pixels.
/// With `flatten`, transparent pictures are put on white (no soft mask).
fn load_image_file(file: &Path, flatten: bool) -> anyhow::Result<(Stream, Option<Stream>, (u32, u32))> {
    let bytes = std::fs::read(file).with_context(|| format!("could not read {}", file.display()))?;
    let mut img = image::load_from_memory(&bytes).with_context(|| format!("{} is not a picture this program can read", file.display()))?;
    if flatten && img.color().has_alpha() {
        let mut rgb = image::RgbImage::new(img.width(), img.height());
        for (x, y, p) in img.to_rgba8().enumerate_pixels() {
            let a = p.0[3] as u32;
            let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
            rgb.put_pixel(x, y, image::Rgb([mix(p.0[0]), mix(p.0[1]), mix(p.0[2])]));
        }
        img = image::DynamicImage::ImageRgb8(rgb);
    }
    let (w, h) = (img.width(), img.height());
    let is_jpeg = bytes.starts_with(&[0xFF, 0xD8]);
    let mut dict = Dictionary::new();
    let mut mask = None;
    let stream = if is_jpeg && matches!(img.color(), image::ColorType::Rgb8 | image::ColorType::L8) {
        // The JPEG as it is.
        dict.set("Type", Object::Name(b"XObject".to_vec()));
        dict.set("Subtype", Object::Name(b"Image".to_vec()));
        dict.set("Width", w as i64);
        dict.set("Height", h as i64);
        dict.set("BitsPerComponent", 8i64);
        dict.set("ColorSpace", Object::Name(if img.color() == image::ColorType::L8 { b"DeviceGray".to_vec() } else { b"DeviceRGB".to_vec() }));
        dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
        Stream::new(dict, bytes).with_compression(false)
    } else {
        if img.color().has_alpha() {
            let alpha: Vec<u8> = img.to_rgba8().pixels().map(|p| p.0[3]).collect();
            let mut md = Dictionary::new();
            md.set("Type", Object::Name(b"XObject".to_vec()));
            md.set("Subtype", Object::Name(b"Image".to_vec()));
            md.set("Width", w as i64);
            md.set("Height", h as i64);
            md.set("BitsPerComponent", 8i64);
            md.set("ColorSpace", Object::Name(b"DeviceGray".to_vec()));
            let mut ms = Stream::new(md, alpha);
            let _ = ms.compress();
            mask = Some(ms);
        }
        image_stream(dict, &img, false)?
    };
    Ok((stream, mask, (w, h)))
}

fn x_len(m: &Mat) -> f64 {
    (m[0] * m[0] + m[1] * m[1]).sqrt()
}

/// Path of the PDFium object drawn by show `k` of a content stream.
fn objects_path(cp: &CPlan, k: usize) -> ObjPath {
    let mut p = cp.path.clone();
    p.push(cp.scan.shows[k].object);
    p
}

/// The operator's original text (for a replacement that changes nothing).
fn op_text(cp: &CPlan, sh: &Show) -> String {
    let op = &cp.scan.ops[sh.op];
    String::from_utf8_lossy(&cp.content[op.start..op.end]).into_owned()
}

/// A displacement on the displayed page (points, y down) in page space.
fn display_to_page_vec(tf: &PageTransform, dx: f64, dy: f64) -> (f64, f64) {
    let o = tf.to_user(0.0, 0.0);
    let p = tf.to_user(dx as f32, dy as f32);
    ((p.0 - o.0) as f64, (p.1 - o.1) as f64)
}

/// Text space advance of tokens in the operator's text state, when the widths are known.
fn tokens_advance(ctx: &Ctx, meta: &FontMeta, sh: &Show, toks: &[Tok], chars: &[char]) -> f64 {
    let mut adv = 0.0;
    let mut k = 0;
    for t in toks {
        match t {
            Tok::Code(c) => {
                let em = if meta.has_widths {
                    *meta.widths.get(&fonts::code_value(c)).unwrap_or(&meta.missing)
                } else {
                    chars.get(k).and_then(|ch| ctx.lib.advance(&meta.family, meta.bold, meta.italic, *ch)).unwrap_or(0.5) as f64
                };
                let ws = if c.as_slice() == [32] { sh.tw } else { 0.0 };
                adv += (em * sh.size + sh.tc + ws) * sh.th;
                k += 1;
            }
            Tok::Kern(n) => adv -= n / 1000.0 * sh.size * sh.th,
            Tok::Rise(_) => {}
        }
    }
    adv
}

/// Horizontal scaling that keeps `new_adv` within `old_adv`, when asked to fit.
fn fit_scale(fit: bool, th: f64, old_adv: f64, new_adv: f64) -> Option<f64> {
    if !fit || old_adv <= 0.0 || new_adv <= old_adv * 1.01 {
        return None;
    }
    Some(th * (old_adv / new_adv).max(0.5))
}

/// The family new text is set in, and whether it is the serif or monospaced default.
fn new_text_family(style: &NewTextStyle) -> (String, bool, bool) {
    let family = match style.family.to_ascii_lowercase().as_str() {
        "" | "sans" | "sans-serif" => "Arial".to_string(),
        "serif" => "Times New Roman".to_string(),
        "mono" | "monospace" => "Courier New".to_string(),
        _ => style.family.clone(),
    };
    let (serif, mono) = (family == "Times New Roman", family == "Courier New");
    (family, serif, mono)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_order_for_mixed_directions() {
        // Left-to-right paragraph with two Hebrew words in the middle.
        assert_eq!(visual_order_of(&[Some(false), Some(true), Some(true), Some(false)], false), vec![0, 2, 1, 3]);
        // Right-to-left paragraph with an English phrase and a number.
        assert_eq!(visual_order_of(&[Some(true), Some(false), Some(false), Some(true)], true), vec![3, 1, 2, 0]);
        assert_eq!(visual_order_of(&[Some(true), None, Some(true)], true), vec![2, 1, 0]);
    }

    #[test]
    fn finds_words_and_cases() {
        let o = FindOptions::default();
        assert_eq!(find_in("Hello hello", "hello", o), vec![(0, 5), (6, 11)]);
        assert_eq!(find_in("Hello hello", "hello", FindOptions { match_case: true, ..o }), vec![(6, 11)]);
        assert_eq!(find_in("cat concat cat", "cat", FindOptions { whole_word: true, ..o }), vec![(0, 3), (11, 14)]);
    }
}

