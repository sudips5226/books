//! Geometry primitives and the intermediate document model shared by the
//! extractor, the OCR engine, the layout analyser and the DOCX writer.
//!
//! All coordinates are in PDF points (1/72 inch) with the origin in the
//! **top-left** corner of the displayed page and `y` growing downwards.

use std::fmt;

/// Axis-aligned rectangle (top-left origin).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub const fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// Builds a rectangle from two arbitrary corners.
    pub fn from_points(ax: f32, ay: f32, bx: f32, by: f32) -> Self {
        Self::new(ax.min(bx), ay.min(by), ax.max(bx), ay.max(by))
    }

    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }

    pub fn cx(&self) -> f32 {
        (self.x0 + self.x1) * 0.5
    }

    pub fn cy(&self) -> f32 {
        (self.y0 + self.y1) * 0.5
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0.0 || self.height() <= 0.0
    }

    pub fn union(&self, o: &Rect) -> Rect {
        Rect::new(
            self.x0.min(o.x0),
            self.y0.min(o.y0),
            self.x1.max(o.x1),
            self.y1.max(o.y1),
        )
    }

    pub fn intersection(&self, o: &Rect) -> Rect {
        Rect::new(
            self.x0.max(o.x0),
            self.y0.max(o.y0),
            self.x1.min(o.x1),
            self.y1.min(o.y1),
        )
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }

    /// Length of the overlap of the two horizontal extents (may be negative = gap).
    pub fn h_overlap(&self, o: &Rect) -> f32 {
        self.x1.min(o.x1) - self.x0.max(o.x0)
    }

    /// Length of the overlap of the two vertical extents (may be negative = gap).
    pub fn v_overlap(&self, o: &Rect) -> f32 {
        self.y1.min(o.y1) - self.y0.max(o.y0)
    }

    /// Fraction of `self`'s area that lies inside `o`.
    pub fn fraction_inside(&self, o: &Rect) -> f32 {
        let a = self.area();
        if a <= 0.0 {
            return if o.contains_point(self.cx(), self.cy()) { 1.0 } else { 0.0 };
        }
        self.intersection(o).area().max(0.0) / a
    }

    pub fn contains_point(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }

    pub fn contains(&self, o: &Rect) -> bool {
        o.x0 >= self.x0 && o.x1 <= self.x1 && o.y0 >= self.y0 && o.y1 <= self.y1
    }

    pub fn expand(&self, d: f32) -> Rect {
        Rect::new(self.x0 - d, self.y0 - d, self.x1 + d, self.y1 + d)
    }

    pub fn union_all<'a>(rects: impl IntoIterator<Item = &'a Rect>) -> Option<Rect> {
        rects.into_iter().fold(None, |acc, r| match acc {
            None => Some(*r),
            Some(a) => Some(a.union(r)),
        })
    }
}

/// 24-bit RGB colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Rgb = Rgb(0, 0, 0);
    pub const WHITE: Rgb = Rgb(255, 255, 255);

    pub fn hex(&self) -> String {
        format!("{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }

    pub fn luminance(&self) -> f32 {
        0.2126 * self.0 as f32 + 0.7152 * self.1 as f32 + 0.0722 * self.2 as f32
    }

    pub fn is_near_white(&self) -> bool {
        self.0 > 245 && self.1 > 245 && self.2 > 245
    }

    /// Snaps almost-black colours (anti-aliasing / CMYK conversion noise) to pure black.
    pub fn snapped(self) -> Rgb {
        if self.0 < 40 && self.1 < 40 && self.2 < 40 {
            Rgb::BLACK
        } else {
            self
        }
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.hex())
    }
}

/// Generic font class, used for substitution when a font is not installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Generic {
    #[default]
    Unknown,
    Serif,
    Sans,
    Mono,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VertAlign {
    #[default]
    Baseline,
    Superscript,
    Subscript,
}

/// Character formatting.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    /// Word-compatible font family name (e.g. "Times New Roman").
    pub font: String,
    /// Font size in points.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Colour of the underline when it is not the text's (a reviewer's mark).
    pub underline_color: Option<Rgb>,
    /// A wavy underline (squiggly review mark).
    pub underline_wavy: bool,
    pub strike: bool,
    pub small_caps: bool,
    pub color: Rgb,
    /// Background highlight behind the run.
    pub highlight: Option<Rgb>,
    pub vert: VertAlign,
    /// Baseline shift in points (positive = raised) for super/subscripts.
    pub baseline_shift: f32,
    /// Generic class of the font (serif / sans / monospace).
    pub generic: Generic,
    /// The glyph comes from a mathematical font (CMMI, Cambria Math, ...).
    pub math: bool,
    /// Extra spacing after each character in points (width compensation).
    pub char_spacing: f32,
    /// Horizontal character scale in percent (width compensation).
    pub char_scale: u16,
    /// The TeX font (`"CMR10"`) whose Word stand-in `font` is: the run takes
    /// that name back when the PDF's program of it is embedded.
    pub source_font: Option<String>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font: "Times New Roman".into(),
            size: 11.0,
            bold: false,
            italic: false,
            underline: false,
            underline_color: None,
            underline_wavy: false,
            strike: false,
            small_caps: false,
            color: Rgb::BLACK,
            highlight: None,
            vert: VertAlign::Baseline,
            baseline_shift: 0.0,
            generic: Generic::Unknown,
            math: false,
            char_spacing: 0.0,
            char_scale: 100,
            source_font: None,
        }
    }
}

impl TextStyle {
    /// Equality used when merging adjacent runs (sizes are compared with a tolerance).
    pub fn same_run_format(&self, o: &TextStyle) -> bool {
        self.font == o.font
            && self.source_font == o.source_font
            && (self.size - o.size).abs() < 0.26
            && self.bold == o.bold
            && self.italic == o.italic
            && self.underline == o.underline
            && self.underline_color == o.underline_color
            && self.underline_wavy == o.underline_wavy
            && self.strike == o.strike
            && self.small_caps == o.small_caps
            && self.color == o.color
            && self.highlight == o.highlight
            && self.vert == o.vert
            && (self.baseline_shift - o.baseline_shift).abs() < 0.3
            && self.math == o.math
            && (self.char_spacing - o.char_spacing).abs() < 0.02
            && self.char_scale == o.char_scale
    }
}

/// A single positioned character.
#[derive(Clone, Debug)]
pub struct Glyph {
    pub ch: char,
    pub bbox: Rect,
    /// Baseline y (top-left origin).
    pub baseline: f32,
    /// Index into [`RawPage::styles`].
    pub style: usize,
    /// The source text stream had whitespace right before this glyph.
    pub space_before: bool,
    /// Hyperlink target index into [`RawPage::links`], if any.
    pub link: Option<usize>,
}

/// A raster image placed on the page.
#[derive(Clone, Debug)]
pub struct RawImage {
    pub bbox: Rect,
    pub data: ImageData,
    /// The image sits behind text (e.g. a watermark or a background).
    pub behind_text: bool,
    /// Drawn over the page (graphic annotations): placed in front of the text without wrapping.
    pub overlay: bool,
    /// Editable shapes for a vector figure (the image is their fallback).
    pub vector: Option<Box<VectorDrawing>>,
    /// Text recognised in the picture (alternative text).
    pub alt: Option<String>,
}

/// One drawing command of a vector path (coordinates relative to the drawing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    CurveTo(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Clone, Debug)]
pub struct VectorShape {
    /// Bounds of the path within the drawing.
    pub bbox: Rect,
    pub cmds: Vec<PathCmd>,
    pub fill: Option<Rgb>,
    /// Stroke colour and width.
    pub stroke: Option<(Rgb, f32)>,
}

#[derive(Clone, Debug)]
pub struct VectorLabel {
    /// Bounds of the text within the drawing.
    pub bbox: Rect,
    pub text: String,
    pub style: TextStyle,
}

/// A simple vector figure rebuilt as editable shapes and text boxes.
#[derive(Clone, Debug, Default)]
pub struct VectorDrawing {
    pub width: f32,
    pub height: f32,
    pub shapes: Vec<VectorShape>,
    pub labels: Vec<VectorLabel>,
}

/// A review comment found as a PDF annotation.
#[derive(Clone, Debug, Default)]
pub struct RawComment {
    /// Where it points on the page.
    pub bbox: Rect,
    pub author: String,
    pub text: String,
    /// ISO 8601 date, if known.
    pub date: Option<String>,
}

/// An interactive form field.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlKind {
    Text { value: String, multiline: bool },
    Check { checked: bool },
    Dropdown { items: Vec<String>, value: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormControl {
    pub name: String,
    pub kind: ControlKind,
    /// Width of the widget on the page (points).
    pub width: f32,
}

/// First code point used to stand for form fields inside the text (plane 15 private use).
pub const CONTROL_BASE: u32 = 0xF0000;

#[derive(Clone, Debug)]
pub struct ImageData {
    /// Encoded bytes (PNG or JPEG), shared by the copies of a picture (a
    /// writer takes one without copying the bytes).
    pub bytes: std::sync::Arc<[u8]>,
    pub ext: &'static str,
    pub px_width: u32,
    pub px_height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleOrientation {
    Horizontal,
    Vertical,
}

/// A thin straight line (table border, underline, separator).
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub bbox: Rect,
    pub orientation: RuleOrientation,
    pub color: Rgb,
    /// Stroke thickness in points.
    pub width: f32,
}

/// A filled rectangle (cell shading, highlight box).
#[derive(Clone, Copy, Debug)]
pub struct FilledBox {
    pub bbox: Rect,
    pub color: Rgb,
}

/// Everything extracted from one PDF page before layout analysis.
#[derive(Clone, Debug, Default)]
pub struct RawPage {
    pub index: usize,
    pub width: f32,
    pub height: f32,
    pub glyphs: Vec<Glyph>,
    pub styles: Vec<TextStyle>,
    pub images: Vec<RawImage>,
    pub rules: Vec<Rule>,
    pub boxes: Vec<FilledBox>,
    pub links: Vec<String>,
    /// The text came from OCR rather than the PDF text layer.
    pub ocr: bool,
    /// Colour of a filled rectangle covering the whole page.
    pub background: Option<Rgb>,
    /// Rotated glyphs with their counter-clockwise angle in degrees.
    pub rotated: Vec<(Glyph, f32)>,
    /// Display equations found on the page (their glyphs are removed).
    pub equations: Vec<crate::math::DisplayEquation>,
    /// Review comments (notes, commented markup).
    pub comments: Vec<RawComment>,
    /// Form fields; each one stands in the text as the character `CONTROL_BASE + index`.
    pub fields: Vec<FormControl>,
    /// Free-text annotations, as editable text boxes.
    pub annotation_boxes: Vec<TextBox>,
}

impl RawPage {
    /// Gives back the room the lists were given beyond what they hold (a
    /// page is kept until every page has been read).
    pub fn shrink_to_fit(&mut self) {
        self.glyphs.shrink_to_fit();
        self.styles.shrink_to_fit();
        self.images.shrink_to_fit();
        self.rules.shrink_to_fit();
        self.boxes.shrink_to_fit();
        self.links.shrink_to_fit();
        self.rotated.shrink_to_fit();
    }

    /// Interns a style and returns its index.
    pub fn style_id(&mut self, style: TextStyle) -> usize {
        if let Some(i) = self.styles.iter().position(|s| *s == style) {
            i
        } else {
            self.styles.push(style);
            self.styles.len() - 1
        }
    }
}

// ---------------------------------------------------------------------------
// Laid-out document model (output of the layout analyser, input of the writer)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum Inline {
    Text {
        text: String,
        style: TextStyle,
        link: Option<String>,
        /// Width of the run's non-space glyphs in the PDF (points), 0 = unknown.
        pdf_width: f32,
        /// Part of `pdf_width` that is letter spacing (PDF `Tc`) rather than glyph width.
        pdf_tracking: f32,
    },
    /// An equation (Office Math).
    Math(Vec<MathNode>),
    /// A Word field (page number, page count) with the text it showed in the PDF.
    Field { kind: FieldKind, text: String, style: TextStyle },
    /// Reference mark of a footnote (index into the document's footnotes).
    FootnoteRef(usize),
    /// An interactive form field (content control).
    Control { control: FormControl, style: TextStyle },
    /// Start of a complex field spanning paragraphs (instruction text), e.g. a TOC.
    FieldBegin(String),
    /// End of the complex field started by [`Inline::FieldBegin`].
    FieldEnd,
    Tab,
    LineBreak,
    /// End of a line in the source PDF. Flow layout joins the lines,
    /// exact layout keeps the break.
    SoftBreak(Joiner),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    PageNumber,
    PageCount,
    /// The text of the nearest heading of this level (1-based), in capitals if `upper`.
    StyleRef { level: u8, upper: bool },
}

/// Numbering format of a list level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumFormat {
    Bullet,
    Decimal,
    LowerLetter,
    UpperLetter,
    LowerRoman,
    UpperRoman,
    /// Hebrew letters by their numeric value (א, ב … י, יא).
    Hebrew,
    /// Arabic letters in alphabetical order (أ, ب, ت …).
    ArabicAlpha,
}

/// A paragraph's membership in a Word list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListRef {
    /// Index into the document's list definitions.
    pub list: usize,
    pub level: u8,
}

/// One level of a list definition.
#[derive(Clone, Debug)]
pub struct ListLevel {
    pub format: NumFormat,
    /// Level text pattern, e.g. "%1." or "(%1)" or "•" (the level's own
    /// number is always `%n` with n = level + 1).
    pub text: String,
    pub start: u32,
    pub marker_style: TextStyle,
    pub indent_left: f32,
    pub hanging: f32,
}

/// A list definition (one abstract numbering per list).
#[derive(Clone, Debug, Default)]
pub struct ListDef {
    pub levels: Vec<ListLevel>,
}

/// Header or footer content.
#[derive(Clone, Debug, Default)]
pub struct HeaderFooter {
    pub blocks: Vec<Block>,
    /// Distance from the page edge (top for headers, bottom for footers), points.
    pub distance: f32,
    /// Height of the content on the source page, points.
    pub height: f32,
    /// Left and right margins of the page it was laid out on (its indents
    /// are moved onto the body margins).
    pub margins: (f32, f32),
}

/// Running heads: header (or footer) text that changes through the document,
/// such as the chapter and section titles of a book.
#[derive(Clone, Debug, Default)]
pub struct RunningHeads {
    /// Complete header/footer variants, one per running title (and side).
    pub variants: Vec<HeaderFooter>,
    /// The variant each page uses, by PDF page index.
    pub pages: crate::HashMap<usize, RunningPage>,
}

#[derive(Clone, Debug, Default)]
pub struct RunningPage {
    /// Index into [`RunningHeads::variants`].
    pub variant: usize,
    /// The running title as printed.
    pub text: String,
    /// The page uses the even-page header/footer (two-sided layouts).
    pub even: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Footnote {
    pub blocks: Vec<Block>,
}

/// Formatting carried by a named style.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleDef {
    pub id: String,
    pub name: String,
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: Rgb,
    /// Outline level for headings (0-based).
    pub outline: Option<u8>,
}

/// Document-wide structures beyond the page bodies.
#[derive(Clone, Debug, Default)]
pub struct DocStructure {
    pub header: Option<HeaderFooter>,
    pub footer: Option<HeaderFooter>,
    /// Even-page variants (two-sided layouts); `header`/`footer` then serve odd pages.
    pub header_even: Option<HeaderFooter>,
    pub footer_even: Option<HeaderFooter>,
    /// The first page lacks the header / the footer that the other pages have.
    pub blank_first_header: bool,
    pub blank_first_footer: bool,
    /// PDF page indices whose page has no header / footer (page-by-page layouts).
    pub pages_without_header: Vec<usize>,
    pub pages_without_footer: Vec<usize>,
    /// Printed page numbers (value, roman numerals) by PDF page index.
    pub page_numbers: crate::HashMap<usize, (i64, bool)>,
    /// Headers/footers whose running title changes from page to page (page-by-page
    /// layouts). Empty when the titles became fields that follow the headings.
    pub running_header: RunningHeads,
    pub running_footer: RunningHeads,
    pub lists: Vec<ListDef>,
    pub footnotes: Vec<Footnote>,
    /// Paragraph styles; the first one is "Normal".
    pub styles: Vec<StyleDef>,
    /// Review comments; paragraphs refer to them by index.
    pub comments: Vec<RawComment>,
}

impl DocStructure {
    /// Every header and footer, running-title variants included.
    pub fn headers_footers_mut(&mut self) -> impl Iterator<Item = &mut HeaderFooter> {
        [self.header.as_mut(), self.footer.as_mut(), self.header_even.as_mut(), self.footer_even.as_mut()]
            .into_iter()
            .flatten()
            .chain(self.running_header.variants.iter_mut())
            .chain(self.running_footer.variants.iter_mut())
    }
}

/// A node of an equation tree (serialised as OMML).
#[derive(Clone, Debug, PartialEq)]
pub enum MathNode {
    /// Plain characters; letters render italic unless `upright`.
    Run { text: String, upright: bool, bold: bool, size: f32 },
    Frac { num: Vec<MathNode>, den: Vec<MathNode> },
    /// Base with optional sub- and superscript.
    Script { base: Vec<MathNode>, sub: Option<Vec<MathNode>>, sup: Option<Vec<MathNode>> },
    Radical { degree: Option<Vec<MathNode>>, body: Vec<MathNode> },
    /// Big operator (∑, ∫, ∏ …) with limits above/below.
    Nary { op: char, sub: Option<Vec<MathNode>>, sup: Option<Vec<MathNode>>, body: Vec<MathNode> },
    /// Delimiters that grow with what they enclose; `None` is an invisible
    /// side (the open right side of a case distinction).
    Delim { open: Option<char>, close: Option<char>, body: Vec<MathNode> },
    /// Rows of cells. `align` has one letter per column (`l`, `c`, `r`);
    /// `gap` is a fixed space between columns in points (Word's default when None).
    Matrix { rows: Vec<Vec<Vec<MathNode>>>, align: String, gap: Option<f32> },
}

impl MathNode {
    /// Linear text of the equation (for search, tests and fallbacks).
    pub fn plain(nodes: &[MathNode]) -> String {
        let mut s = String::new();
        for n in nodes {
            match n {
                MathNode::Run { text, .. } => s.push_str(text),
                MathNode::Frac { num, den } => {
                    s.push('(');
                    s.push_str(&Self::plain(num));
                    s.push_str(")/(");
                    s.push_str(&Self::plain(den));
                    s.push(')');
                }
                MathNode::Script { base, sub, sup } => {
                    s.push_str(&Self::plain(base));
                    if let Some(b) = sub {
                        s.push('_');
                        s.push_str(&Self::plain(b));
                    }
                    if let Some(p) = sup {
                        s.push('^');
                        s.push_str(&Self::plain(p));
                    }
                }
                MathNode::Radical { degree, body } => {
                    s.push('√');
                    if let Some(d) = degree {
                        s.push_str(&Self::plain(d));
                    }
                    s.push('(');
                    s.push_str(&Self::plain(body));
                    s.push(')');
                }
                MathNode::Nary { op, sub, sup, body } => {
                    s.push(*op);
                    if let Some(b) = sub {
                        s.push('_');
                        s.push_str(&Self::plain(b));
                    }
                    if let Some(p) = sup {
                        s.push('^');
                        s.push_str(&Self::plain(p));
                    }
                    s.push_str(&Self::plain(body));
                }
                MathNode::Delim { open, close, body } => {
                    s.extend(open);
                    s.push_str(&Self::plain(body));
                    s.extend(close);
                }
                MathNode::Matrix { rows, .. } => {
                    let rows: Vec<String> = rows.iter().map(|r| r.iter().map(|c| Self::plain(c)).collect::<Vec<_>>().join("&")).collect();
                    s.push_str(&rows.join(";"));
                }
            }
        }
        s
    }
}

/// How two source lines are joined in flow layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joiner {
    /// Insert a space.
    Space,
    /// Join directly (line ended with a dash or slash).
    Direct,
    /// The line ended with a hyphenation hyphen which was removed; exact layout re-inserts it.
    Hyphen,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, Debug)]
pub struct TabStop {
    /// Position relative to the paragraph's container left edge, in points.
    pub pos: f32,
    pub kind: TabKind,
    /// Dot leader (tables of contents).
    pub leader: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Paragraph {
    pub inlines: Vec<Inline>,
    pub align: Align,
    /// Left indent relative to the container (points).
    pub indent_left: f32,
    pub indent_right: f32,
    /// First-line indent; negative = hanging indent.
    pub indent_first: f32,
    pub space_before: f32,
    pub space_after: f32,
    /// Exact line pitch in points (None = single spacing).
    pub line_pitch: Option<f32>,
    /// Baseline of the first line on the source page.
    pub first_baseline: f32,
    /// Number of lines on the source page.
    pub n_lines: usize,
    /// Dominant font size of the paragraph.
    pub font_size: f32,
    pub tabs: Vec<TabStop>,
    /// Heading level 1..=3, if detected.
    pub heading: Option<u8>,
    /// Bounding box on the source page.
    pub bbox: Rect,
    /// Background shading.
    pub shading: Option<Rgb>,
    /// Right-to-left paragraph (Arabic, Hebrew …). Indents and alignment are
    /// then expressed relative to the reading direction (left = start).
    pub rtl: bool,
    /// Named paragraph style (id), if any.
    pub style: Option<String>,
    /// Word list membership (the marker text has been removed).
    pub list: Option<ListRef>,
    /// Bookmark names starting at this paragraph (targets of links and of the TOC).
    pub bookmarks: Vec<String>,
    /// Comments (indices into the document's comments) anchored to this paragraph.
    pub comments: Vec<usize>,
}

impl Paragraph {
    pub fn plain_text(&self) -> String {
        let mut s = String::new();
        for i in &self.inlines {
            match i {
                Inline::Text { text, .. } => s.push_str(text),
                Inline::Math(m) => s.push_str(&MathNode::plain(m)),
                Inline::Field { text, .. } => s.push_str(text),
                Inline::FootnoteRef(_) | Inline::FieldBegin(_) | Inline::FieldEnd => {}
                Inline::Control { control, .. } => match &control.kind {
                    ControlKind::Text { value, .. } => s.push_str(value),
                    ControlKind::Check { checked } => s.push(if *checked { '☒' } else { '☐' }),
                    ControlKind::Dropdown { value, .. } => s.push_str(value),
                },
                Inline::Tab => s.push('\t'),
                Inline::LineBreak => s.push('\n'),
                Inline::SoftBreak(Joiner::Space) => s.push(' '),
                Inline::SoftBreak(_) => {}
            }
        }
        s
    }

    /// Largest font size used in the paragraph.
    pub fn max_font_size(&self) -> f32 {
        self.inlines
            .iter()
            .filter_map(|i| match i {
                Inline::Text { style, .. } => Some(style.size),
                _ => None,
            })
            .fold(0.0, f32::max)
    }
}

#[derive(Clone, Debug)]
pub struct Border {
    pub color: Rgb,
    pub width: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub blocks: Vec<Block>,
    /// Number of grid columns this cell spans.
    pub col_span: usize,
    /// This cell continues a vertical merge started above.
    pub v_merge_continue: bool,
    /// This cell starts a vertical merge.
    pub v_merge_start: bool,
    pub shading: Option<Rgb>,
    pub border_top: Option<Border>,
    pub border_bottom: Option<Border>,
    pub border_left: Option<Border>,
    pub border_right: Option<Border>,
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// Minimum row height in points.
    pub height: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    /// Width of each grid column in points.
    pub col_widths: Vec<f32>,
    pub rows: Vec<Row>,
    /// Left offset relative to the container (points).
    pub indent: f32,
    pub space_before: f32,
    pub bbox: Rect,
    /// A layout table (multi-column text) rather than a data table.
    pub layout_only: bool,
    /// Right-to-left table: columns are stored in reading order (right to left)
    /// and `indent` is measured from the right edge.
    pub bidi: bool,
    /// Leading rows that repeat at the top of every page the table spans.
    pub header_rows: usize,
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub data: ImageData,
    pub width: f32,
    pub height: f32,
    pub bbox: Rect,
    pub indent: f32,
    pub space_before: f32,
    pub align: Align,
    /// Floating picture anchored at its absolute page position: behind the
    /// text (true) or with square text wrapping (false). Only used for
    /// pictures in [`PageLayout::floating`].
    pub behind_text: bool,
    /// Floating in front of the text without wrapping (graphic annotations).
    pub overlay: bool,
    /// Editable shapes (the picture is their fallback).
    pub vector: Option<Box<VectorDrawing>>,
    /// Alternative text (recognised text of the picture).
    pub alt: Option<String>,
}

/// A horizontal separator line.
#[derive(Clone, Debug)]
pub struct RuleBlock {
    pub bbox: Rect,
    pub color: Rgb,
    pub width: f32,
    pub indent_left: f32,
    pub indent_right: f32,
    pub space_before: f32,
}

#[derive(Clone, Debug)]
pub enum Block {
    Paragraph(Paragraph),
    Table(Table),
    Picture(Picture),
    Rule(RuleBlock),
}

impl Block {
    pub fn bbox(&self) -> Rect {
        match self {
            Block::Paragraph(p) => p.bbox,
            Block::Table(t) => t.bbox,
            Block::Picture(p) => p.bbox,
            Block::Rule(r) => r.bbox,
        }
    }
}

/// Text that is not horizontal (rotated lines and vertical East Asian
/// columns) or a free-text annotation, written as a positioned text box.
#[derive(Clone, Debug, Default)]
pub struct TextBox {
    pub inlines: Vec<Inline>,
    /// Centre of the text on the page.
    pub cx: f32,
    pub cy: f32,
    /// Size of the unrotated box: horizontal text runs along `width`;
    /// vertical text is a column `width` wide and `height` tall.
    pub width: f32,
    pub height: f32,
    /// Clockwise rotation in degrees.
    pub rotation: f32,
    /// Vertical East Asian layout (characters upright, top to bottom).
    pub vertical: bool,
    /// Background and border (width in points) of the box.
    pub fill: Option<Rgb>,
    pub border: Option<(Rgb, f32)>,
    /// Lines wrap at the box's width, starting at the top, `inset` points
    /// from its edges (otherwise one line centred in the box).
    pub wrap: bool,
    pub inset: f32,
    pub align: Align,
    /// A free-text annotation of the PDF.
    pub annotation: bool,
}

/// A fully analysed page ready for serialisation.
#[derive(Clone, Debug, Default)]
pub struct PageLayout {
    pub index: usize,
    pub width: f32,
    pub height: f32,
    pub margin_left: f32,
    pub margin_right: f32,
    pub margin_top: f32,
    pub margin_bottom: f32,
    pub blocks: Vec<Block>,
    /// Pictures anchored at absolute positions (backgrounds, watermarks,
    /// figures with text flowing beside them).
    pub floating: Vec<Picture>,
    /// Rotated or vertical text placed in text boxes.
    pub text_boxes: Vec<TextBox>,
    pub ocr: bool,
    /// Lowest point of the body content on the page (points from the top).
    pub content_bottom: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_ops() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 15.0, 20.0);
        assert_eq!(a.union(&b), Rect::new(0.0, 0.0, 15.0, 20.0));
        assert!(a.intersects(&b));
        assert_eq!(a.h_overlap(&b), 5.0);
        assert!((a.fraction_inside(&b) - 0.25).abs() < 1e-6);
        assert_eq!(Rect::from_points(3.0, 4.0, 1.0, 2.0), Rect::new(1.0, 2.0, 3.0, 4.0));
    }

    #[test]
    fn colour_snapping() {
        assert_eq!(Rgb(20, 25, 30).snapped(), Rgb::BLACK);
        assert_eq!(Rgb(200, 0, 0).snapped(), Rgb(200, 0, 0));
        assert_eq!(Rgb(255, 0, 16).hex(), "FF0010");
    }
}
