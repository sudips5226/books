//! An OpenDocument text file (.odt), as LibreOffice and other office
//! programs open it: styled text, headings, lists, tables, pictures,
//! footnotes and equations (MathML formula objects).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Seek, Write};

use super::{box_paragraph, is_empty, items, mathml_office, table_grid, xml, Item, Pictures};
use crate::docx::DocMeta;
use crate::model::{Align, Block, Border, ControlKind, FieldKind, Inline, Joiner, ListLevel, MathNode, NumFormat, PageLayout, Paragraph, Picture, Table, TextStyle, VertAlign};

const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:math="http://www.w3.org/1998/Math/MathML""#;

/// Automatic styles of one family, numbered as they are first used.
#[derive(Default)]
struct Styles {
    props: Vec<String>,
    seen: HashMap<String, usize>,
}

impl Styles {
    /// The number of the style with these properties.
    fn get(&mut self, props: String) -> usize {
        if let Some(&n) = self.seen.get(&props) {
            return n;
        }
        self.props.push(props.clone());
        self.seen.insert(props, self.props.len());
        self.props.len()
    }
}

fn pt(v: f32) -> String {
    format!("{:.2}pt", v.max(0.0))
}

fn border(b: &Option<Border>) -> String {
    match b {
        Some(b) if b.width > 0.0 => format!("{:.2}pt solid #{}", b.width.max(0.25), b.color.hex()),
        _ => "none".into(),
    }
}

/// The value of `style:num-format` for a list level.
fn num_format(f: NumFormat) -> &'static str {
    match f {
        NumFormat::Bullet | NumFormat::Decimal => "1",
        NumFormat::LowerLetter => "a",
        NumFormat::UpperLetter => "A",
        NumFormat::LowerRoman => "i",
        NumFormat::UpperRoman => "I",
        NumFormat::Hebrew => "א, ב, ג, ...",
        NumFormat::ArabicAlpha => "أ, ب, ت, ...",
    }
}

/// One level of a list style.
fn list_level_style(n: usize, l: &ListLevel) -> String {
    let geometry = format!(
        r#"<style:list-level-properties text:list-level-position-and-space-mode="label-alignment"><style:list-level-label-alignment text:label-followed-by="listtab" text:list-tab-stop-position="{}" fo:text-indent="-{}" fo:margin-left="{}"/></style:list-level-properties>"#,
        pt(l.indent_left),
        pt(l.hanging),
        pt(l.indent_left)
    );
    if l.format == NumFormat::Bullet {
        let c = l.text.chars().next().filter(|c| !c.is_whitespace()).unwrap_or('•');
        return format!(r#"<text:list-level-style-bullet text:level="{n}" text:bullet-char="{}">{geometry}</text:list-level-style-bullet>"#, xml(&c.to_string()));
    }
    // "%1." → suffix "."; "(%2)" → prefix "(" and suffix ")"; "%1.%2." shows two levels.
    let first = l.text.find('%').unwrap_or(0);
    let last = l.text.rfind('%').map(|k| k + 2).unwrap_or(0).min(l.text.len());
    let prefix = &l.text[..first];
    let suffix = if l.text.is_char_boundary(last) { &l.text[last..] } else { "" };
    let shown = l.text.matches('%').count().max(1);
    let mut attrs = format!(r#"text:level="{n}" style:num-format="{}""#, xml(num_format(l.format)));
    if !prefix.is_empty() {
        let _ = write!(attrs, r#" style:num-prefix="{}""#, xml(prefix));
    }
    if !suffix.is_empty() {
        let _ = write!(attrs, r#" style:num-suffix="{}""#, xml(suffix));
    }
    if shown > 1 {
        let _ = write!(attrs, r#" text:display-levels="{shown}""#);
    }
    if l.start != 1 {
        let _ = write!(attrs, r#" text:start-value="{}""#, l.start);
    }
    format!("<text:list-level-style-number {attrs}>{geometry}</text:list-level-style-number>")
}

struct Odt<'a> {
    meta: &'a DocMeta,
    out: String,
    text: Styles,
    para: Styles,
    cells: Styles,
    columns: Styles,
    tables: Styles,
    pictures: Pictures,
    /// MathML of each formula object.
    formulas: Vec<String>,
    /// Open lists (the document's list each belongs to).
    lists: Vec<usize>,
    /// The `xml:id` of each list's latest outer element, to continue its numbering.
    list_ids: HashMap<usize, String>,
    list_count: usize,
    notes: usize,
    table_count: usize,
}

impl<'a> Odt<'a> {
    fn new(meta: &'a DocMeta) -> Self {
        Odt {
            meta,
            out: String::new(),
            text: Styles::default(),
            para: Styles::default(),
            cells: Styles::default(),
            columns: Styles::default(),
            tables: Styles::default(),
            pictures: Pictures::default(),
            formulas: Vec::new(),
            lists: Vec::new(),
            list_ids: HashMap::new(),
            list_count: 0,
            notes: 0,
            table_count: 0,
        }
    }

    fn text_style(&mut self, s: &TextStyle) -> String {
        let mut p = String::new();
        let font = xml(&s.font);
        let _ = write!(p, r#"fo:font-family="{font}" style:font-family-asian="{font}" style:font-family-complex="{font}""#);
        if s.size > 0.0 {
            let size = pt(s.size);
            let _ = write!(p, r#" fo:font-size="{size}" style:font-size-asian="{size}" style:font-size-complex="{size}""#);
        }
        if s.bold {
            p.push_str(r#" fo:font-weight="bold" style:font-weight-asian="bold" style:font-weight-complex="bold""#);
        }
        if s.italic {
            p.push_str(r#" fo:font-style="italic" style:font-style-asian="italic" style:font-style-complex="italic""#);
        }
        if s.underline {
            let kind = if s.underline_wavy { "wave" } else { "solid" };
            let color = s.underline_color.map(|c| format!("#{}", c.hex())).unwrap_or_else(|| "font-color".into());
            let _ = write!(p, r#" style:text-underline-style="{kind}" style:text-underline-width="auto" style:text-underline-color="{color}""#);
        }
        if s.strike {
            p.push_str(r#" style:text-line-through-style="solid""#);
        }
        if s.small_caps {
            p.push_str(r#" fo:font-variant="small-caps""#);
        }
        if s.color != crate::model::Rgb::BLACK {
            let _ = write!(p, r##" fo:color="#{}""##, s.color.hex());
        }
        if let Some(h) = s.highlight {
            let _ = write!(p, r##" fo:background-color="#{}""##, h.hex());
        }
        // A measured shift raises the text at its own size; otherwise the
        // office program's smaller script.
        if s.baseline_shift.abs() >= 0.5 && s.size > 0.0 {
            let _ = write!(p, r#" style:text-position="{:.0}% 100%""#, s.baseline_shift / s.size * 100.0);
        } else {
            match s.vert {
                VertAlign::Superscript => p.push_str(r#" style:text-position="super 58%""#),
                VertAlign::Subscript => p.push_str(r#" style:text-position="sub 58%""#),
                VertAlign::Baseline => {}
            }
        }
        format!("T{}", self.text.get(p))
    }

    /// The style of a paragraph: its parent with the alignment, direction
    /// and indents the paragraph has.
    fn para_style(&mut self, p: &Paragraph, parent: &str, in_list: bool) -> String {
        let mut props = String::new();
        let align = match (p.align, p.rtl) {
            (Align::Center, _) => Some("center"),
            (Align::Justify, _) => Some("justify"),
            (Align::Right, false) | (Align::Left, true) => Some("end"),
            _ => None,
        };
        if let Some(a) = align {
            let _ = write!(props, r#" fo:text-align="{a}""#);
        }
        if p.rtl {
            props.push_str(r#" style:writing-mode="rl-tb""#);
        }
        if !in_list && p.heading.is_none() {
            if p.indent_left > 1.0 {
                let _ = write!(props, r#" fo:margin-left="{}""#, pt(p.indent_left));
            }
            if p.indent_right > 1.0 {
                let _ = write!(props, r#" fo:margin-right="{}""#, pt(p.indent_right));
            }
            if p.indent_first.abs() > 1.0 {
                let _ = write!(props, r#" fo:text-indent="{:.2}pt""#, p.indent_first);
            }
        }
        if let Some(bg) = p.shading {
            let _ = write!(props, r##" fo:background-color="#{}""##, bg.hex());
        }
        if props.is_empty() {
            return parent.to_string();
        }
        let n = self.para.get(format!("{parent}|{props}"));
        format!("P{n}")
    }

    fn items(&mut self, items: &[Item]) {
        for it in items {
            match it {
                Item::PageStart => {}
                Item::Block(b) => self.block(b),
                Item::Floating(p) => {
                    self.close_lists();
                    self.picture(p);
                }
                Item::TextBox(t) => {
                    self.close_lists();
                    let p = box_paragraph(t);
                    if !is_empty(&p) {
                        self.paragraph(&p, "Quotations");
                    }
                }
            }
        }
        self.close_lists();
    }

    fn block(&mut self, b: &Block) {
        if !matches!(b, Block::Paragraph(p) if p.list.is_some()) {
            self.close_lists();
        }
        match b {
            Block::Paragraph(p) if p.list.is_some() => self.list_item(p),
            Block::Paragraph(p) => {
                if !is_empty(p) || !p.bookmarks.is_empty() {
                    self.paragraph(p, "Standard");
                }
            }
            Block::Table(t) => self.table(t),
            Block::Picture(p) => self.picture(p),
            Block::Rule(_) => self.out.push_str(r#"<text:p text:style-name="Horizontal_20_Line"/>"#),
        }
    }

    fn close_lists(&mut self) {
        while self.lists.pop().is_some() {
            self.out.push_str("</text:list-item></text:list>");
        }
    }

    fn list_item(&mut self, p: &Paragraph) {
        let r = p.list.unwrap();
        let depth = r.level as usize + 1;
        while self.lists.len() > depth {
            self.lists.pop();
            self.out.push_str("</text:list-item></text:list>");
        }
        if self.lists.len() == depth && self.lists.last().is_some_and(|l| *l != r.list) {
            self.lists.pop();
            self.out.push_str("</text:list-item></text:list>");
        }
        if self.lists.len() == depth {
            self.out.push_str("</text:list-item><text:list-item>");
        }
        while self.lists.len() < depth {
            if self.lists.is_empty() {
                self.list_count += 1;
                let id = format!("list{}", self.list_count);
                let _ = write!(self.out, r#"<text:list xml:id="{id}" text:style-name="L{}""#, r.list + 1);
                if let Some(prev) = self.list_ids.insert(r.list, id) {
                    let _ = write!(self.out, r#" text:continue-list="{prev}""#);
                }
                self.out.push_str("><text:list-item>");
            } else {
                self.out.push_str("<text:list><text:list-item>");
            }
            self.lists.push(r.list);
        }
        let style = self.para_style(p, "List_20_Paragraph", true);
        let body = self.inlines(p);
        let _ = write!(self.out, r#"<text:p text:style-name="{style}">{body}</text:p>"#);
    }

    fn paragraph(&mut self, p: &Paragraph, parent: &str) {
        let display = p.inlines.iter().all(|i| matches!(i, Inline::Math(_) | Inline::SoftBreak(_))) && p.inlines.iter().any(|i| matches!(i, Inline::Math(_)));
        if display {
            let mut body = String::new();
            for i in &p.inlines {
                if let Inline::Math(m) = i {
                    body.push_str(&self.formula(m, true));
                }
            }
            let _ = write!(self.out, r#"<text:p text:style-name="Formula">{body}</text:p>"#);
            return;
        }
        let body = self.inlines(p);
        match p.heading {
            Some(h) => {
                let h = h.clamp(1, 6);
                let style = self.para_style(p, &format!("Heading_20_{h}"), false);
                let _ = write!(self.out, r#"<text:h text:style-name="{style}" text:outline-level="{h}">{body}</text:h>"#);
            }
            None => {
                let style = self.para_style(p, parent, false);
                let _ = write!(self.out, r#"<text:p text:style-name="{style}">{body}</text:p>"#);
            }
        }
    }

    /// An equation as a formula object in a frame.
    fn formula(&mut self, m: &[MathNode], display: bool) -> String {
        self.formulas.push(mathml_office(m, display));
        let n = self.formulas.len();
        // No size: the office program measures the formula when it loads it
        // (a size given would stretch the formula to fill it).
        format!(
            r#"<draw:frame draw:style-name="fr2" draw:name="Formula{n}" text:anchor-type="as-char" draw:z-index="0"><draw:object xlink:href="./Object {n}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/><svg:desc>{}</svg:desc></draw:frame>"#,
            xml(&MathNode::plain(m))
        )
    }

    /// The text of a paragraph: spans of each look, links, notes, fields.
    fn inlines(&mut self, p: &Paragraph) -> String {
        let mut out = String::new();
        for b in &p.bookmarks {
            let _ = write!(out, r#"<text:bookmark text:name="{}"/>"#, xml(b));
        }
        let mut link: Option<&str> = None;
        let mut span: Option<(String, String)> = None; // (style, text)
        // A space was written last (more spaces must be <text:s/>); true at the start.
        let mut after_space = true;
        let flush = |out: &mut String, span: &mut Option<(String, String)>| {
            if let Some((s, t)) = span.take() {
                let _ = write!(out, r#"<text:span text:style-name="{s}">{t}</text:span>"#);
            }
        };
        let spaced = |text: &str, after_space: &mut bool| {
            let mut s = String::new();
            for c in text.chars() {
                if c == ' ' {
                    if *after_space {
                        s.push_str("<text:s/>");
                    } else {
                        s.push(' ');
                    }
                    *after_space = true;
                } else {
                    s.push_str(&xml(&c.to_string()));
                    *after_space = false;
                }
            }
            s
        };
        let all_links = super::links(&p.inlines);
        for (k, i) in p.inlines.iter().enumerate() {
            let this_link = all_links[k];
            if this_link != link {
                flush(&mut out, &mut span);
                if link.is_some() {
                    out.push_str("</text:a>");
                }
                if let Some(l) = this_link {
                    let _ = write!(out, r#"<text:a xlink:type="simple" xlink:href="{}">"#, xml(l));
                }
                link = this_link;
            }
            match i {
                Inline::Text { text, style, .. } => {
                    let name = self.text_style(style);
                    let t = spaced(text, &mut after_space);
                    match &mut span {
                        Some((s, body)) if *s == name => body.push_str(&t),
                        _ => {
                            flush(&mut out, &mut span);
                            span = Some((name, t));
                        }
                    }
                }
                Inline::SoftBreak(Joiner::Space) => {
                    let t = spaced(" ", &mut after_space);
                    match &mut span {
                        Some((_, body)) => body.push_str(&t),
                        None => out.push_str(&t),
                    }
                }
                Inline::SoftBreak(_) | Inline::FieldBegin(_) | Inline::FieldEnd => {}
                Inline::Tab => {
                    flush(&mut out, &mut span);
                    out.push_str("<text:tab/>");
                    after_space = false;
                }
                Inline::LineBreak => {
                    flush(&mut out, &mut span);
                    out.push_str("<text:line-break/>");
                    after_space = true;
                }
                Inline::Math(m) => {
                    flush(&mut out, &mut span);
                    let f = self.formula(m, false);
                    out.push_str(&f);
                    after_space = false;
                }
                Inline::Field { kind, text, style } => {
                    flush(&mut out, &mut span);
                    let name = self.text_style(style);
                    let t = xml(text);
                    let field = match kind {
                        FieldKind::PageNumber => format!(r#"<text:page-number text:select-page="current">{t}</text:page-number>"#),
                        FieldKind::PageCount => format!("<text:page-count>{t}</text:page-count>"),
                        FieldKind::StyleRef { .. } => t,
                    };
                    let _ = write!(out, r#"<text:span text:style-name="{name}">{field}</text:span>"#);
                    after_space = false;
                }
                Inline::FootnoteRef(n) => {
                    flush(&mut out, &mut span);
                    self.notes += 1;
                    let k = self.notes;
                    let saved = std::mem::take(&mut self.out);
                    let lists = std::mem::take(&mut self.lists);
                    if let Some(note) = self.meta.structure.footnotes.get(*n) {
                        for b in &note.blocks {
                            match b {
                                Block::Paragraph(np) if np.list.is_none() => {
                                    if !is_empty(np) {
                                        self.paragraph(np, "Footnote");
                                    }
                                }
                                b => self.block(b),
                            }
                        }
                        self.close_lists();
                    }
                    let mut body = std::mem::replace(&mut self.out, saved);
                    self.lists = lists;
                    if body.is_empty() {
                        body = r#"<text:p text:style-name="Footnote"/>"#.into();
                    }
                    let _ = write!(out, r#"<text:note text:id="ftn{k}" text:note-class="footnote"><text:note-citation>{k}</text:note-citation><text:note-body>{body}</text:note-body></text:note>"#);
                    after_space = false;
                }
                Inline::Control { control, style } => {
                    flush(&mut out, &mut span);
                    let v = match &control.kind {
                        ControlKind::Text { value, .. } | ControlKind::Dropdown { value, .. } => value.clone(),
                        ControlKind::Check { checked } => if *checked { "☒" } else { "☐" }.to_string(),
                    };
                    let name = self.text_style(style);
                    let t = spaced(&v, &mut after_space);
                    let _ = write!(out, r#"<text:span text:style-name="{name}">{t}</text:span>"#);
                }
            }
        }
        flush(&mut out, &mut span);
        if link.is_some() {
            out.push_str("</text:a>");
        }
        out
    }

    fn table(&mut self, t: &Table) {
        if t.layout_only {
            for row in &t.rows {
                for cell in &row.cells {
                    for b in &cell.blocks {
                        self.block(b);
                    }
                }
            }
            self.close_lists();
            return;
        }
        self.table_count += 1;
        let grid = table_grid(t);
        let cols = grid.iter().flat_map(|r| r.iter().map(|&(_, c, s, _)| c + s)).max().unwrap_or(1).max(t.col_widths.len());
        let widths: Vec<f32> = (0..cols).map(|c| t.col_widths.get(c).copied().filter(|w| *w > 1.0).unwrap_or(72.0)).collect();
        let total: f32 = widths.iter().sum();
        let mut props = format!(r#"style:width="{}" table:align="left""#, pt(total));
        if t.indent > 1.0 {
            let _ = write!(props, r#" fo:margin-left="{}""#, pt(t.indent));
        }
        if t.bidi {
            props.push_str(r#" style:writing-mode="rl-tb""#);
        }
        let ts = self.tables.get(props);
        let _ = write!(self.out, r#"<table:table table:name="Table{}" table:style-name="Ta{ts}">"#, self.table_count);
        for w in &widths {
            let c = self.columns.get(format!(r#"style:column-width="{}""#, pt(*w)));
            let _ = write!(self.out, r#"<table:table-column table:style-name="Co{c}"/>"#);
        }
        // Which grid places are covered by a merged cell.
        let mut covered = vec![vec![false; cols]; t.rows.len()];
        for (ri, r) in grid.iter().enumerate() {
            for &(_, col, span, rows) in r {
                for row in covered.iter_mut().skip(ri).take(rows) {
                    for c in row.iter_mut().skip(col).take(span) {
                        *c = true;
                    }
                }
            }
        }
        let heads = t.header_rows.min(t.rows.len());
        for (ri, row) in t.rows.iter().enumerate() {
            if ri == 0 && heads > 0 {
                self.out.push_str("<table:table-header-rows>");
            }
            self.out.push_str("<table:table-row>");
            let mut col = 0;
            for &(ci, start, span, rows) in &grid[ri] {
                while col < start {
                    // A place another cell covers (or none fills).
                    if covered[ri][col] {
                        self.out.push_str("<table:covered-table-cell/>");
                    } else {
                        self.out.push_str(r#"<table:table-cell office:value-type="string"><text:p text:style-name="Table_20_Contents"/></table:table-cell>"#);
                    }
                    col += 1;
                }
                let cell = &row.cells[ci];
                let mut props = format!(
                    r#"fo:padding="2pt" fo:border-top="{}" fo:border-bottom="{}" fo:border-left="{}" fo:border-right="{}""#,
                    border(&cell.border_top),
                    border(&cell.border_bottom),
                    border(&cell.border_left),
                    border(&cell.border_right)
                );
                if let Some(bg) = cell.shading {
                    let _ = write!(props, r##" fo:background-color="#{}""##, bg.hex());
                }
                let cs = self.cells.get(props);
                let mut attrs = format!(r#"table:style-name="Ce{cs}" office:value-type="string""#);
                if span > 1 {
                    let _ = write!(attrs, r#" table:number-columns-spanned="{span}""#);
                }
                if rows > 1 {
                    let _ = write!(attrs, r#" table:number-rows-spanned="{rows}""#);
                }
                let _ = write!(self.out, "<table:table-cell {attrs}>");
                let saved = std::mem::take(&mut self.out);
                let lists = std::mem::take(&mut self.lists);
                for b in &cell.blocks {
                    match b {
                        Block::Paragraph(p) if p.list.is_none() => {
                            self.close_lists();
                            self.paragraph(p, if ri < heads { "Table_20_Heading" } else { "Table_20_Contents" });
                        }
                        b => self.block(b),
                    }
                }
                self.close_lists();
                self.lists = lists;
                let mut body = std::mem::replace(&mut self.out, saved);
                if body.is_empty() {
                    body = r#"<text:p text:style-name="Table_20_Contents"/>"#.into();
                }
                self.out.push_str(&body);
                self.out.push_str("</table:table-cell>");
                col = start + span;
                for _ in 1..span {
                    self.out.push_str("<table:covered-table-cell/>");
                }
            }
            while col < cols {
                if covered[ri][col] {
                    self.out.push_str("<table:covered-table-cell/>");
                } else {
                    self.out.push_str(r#"<table:table-cell office:value-type="string"><text:p text:style-name="Table_20_Contents"/></table:table-cell>"#);
                }
                col += 1;
            }
            self.out.push_str("</table:table-row>");
            if ri + 1 == heads {
                self.out.push_str("</table:table-header-rows>");
            }
        }
        self.out.push_str("</table:table>");
    }

    fn picture(&mut self, p: &Picture) {
        let name = self.pictures.name(&p.data);
        let style = match p.align {
            Align::Center => "Picture_20_Center",
            Align::Right => "Picture_20_Right",
            _ => "Standard",
        };
        let n = self.pictures.files.len();
        let desc = p.alt.as_deref().map(|a| format!("<svg:desc>{}</svg:desc>", xml(a))).unwrap_or_default();
        let _ = write!(
            self.out,
            r#"<text:p text:style-name="{style}"><draw:frame draw:style-name="fr1" draw:name="Image{n}" text:anchor-type="as-char" svg:width="{}" svg:height="{}" draw:z-index="0"><draw:image xlink:href="Pictures/{name}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>{desc}</draw:frame></text:p>"#,
            pt(p.width.max(1.0)),
            pt(p.height.max(1.0))
        );
    }

    /// The automatic styles of the content.
    fn automatic_styles(&self) -> String {
        let mut s = String::from("<office:automatic-styles>");
        s.push_str(r#"<style:style style:name="fr1" style:family="graphic"><style:graphic-properties style:vertical-pos="top" style:vertical-rel="baseline" fo:border="none" fo:padding="0pt"/></style:style>"#);
        s.push_str(r#"<style:style style:name="fr2" style:family="graphic"><style:graphic-properties style:vertical-pos="middle" style:vertical-rel="text" fo:border="none" fo:padding="0pt"/></style:style>"#);
        for (i, p) in self.text.props.iter().enumerate() {
            let _ = write!(s, r#"<style:style style:name="T{}" style:family="text"><style:text-properties {p}/></style:style>"#, i + 1);
        }
        for (i, p) in self.para.props.iter().enumerate() {
            let (parent, props) = p.split_once('|').unwrap_or(("Standard", p));
            let _ = write!(s, r#"<style:style style:name="P{}" style:family="paragraph" style:parent-style-name="{parent}"><style:paragraph-properties{props}/></style:style>"#, i + 1);
        }
        for (i, p) in self.tables.props.iter().enumerate() {
            let _ = write!(s, r#"<style:style style:name="Ta{}" style:family="table"><style:table-properties {p}/></style:style>"#, i + 1);
        }
        for (i, p) in self.columns.props.iter().enumerate() {
            let _ = write!(s, r#"<style:style style:name="Co{}" style:family="table-column"><style:table-column-properties {p}/></style:style>"#, i + 1);
        }
        for (i, p) in self.cells.props.iter().enumerate() {
            let _ = write!(s, r#"<style:style style:name="Ce{}" style:family="table-cell"><style:table-cell-properties {p}/></style:style>"#, i + 1);
        }
        // A list style for each list of the document.
        for (i, def) in self.meta.structure.lists.iter().enumerate() {
            let _ = write!(s, r#"<text:list-style style:name="L{}">"#, i + 1);
            for (n, l) in def.levels.iter().enumerate().take(10) {
                s.push_str(&list_level_style(n + 1, l));
            }
            s.push_str("</text:list-style>");
        }
        s.push_str("</office:automatic-styles>");
        s
    }
}

/// The named styles and the page.
fn styles_xml(first: Option<&PageLayout>, lang: &str) -> String {
    let (w, h, ml, mr, mt, mb) = first.map(|p| (p.width, p.height, p.margin_left, p.margin_right, p.margin_top, p.margin_bottom)).unwrap_or((612.0, 792.0, 72.0, 72.0, 72.0, 72.0));
    let margin = |m: f32| pt(m.clamp(18.0, 144.0));
    let language = if lang.len() == 2 { format!(r#" fo:language="{lang}""#) } else { String::new() };
    let heading = |n: u8, size: f32, italic: bool| {
        let it = if italic { r#" fo:font-style="italic""# } else { "" };
        format!(
            r#"<style:style style:name="Heading_20_{n}" style:display-name="Heading {n}" style:family="paragraph" style:parent-style-name="Heading" style:next-style-name="Standard" style:default-outline-level="{n}" style:class="text"><style:text-properties fo:font-size="{}" style:font-size-complex="{}" fo:font-weight="bold" style:font-weight-complex="bold"{it}/></style:style>"#,
            pt(size),
            pt(size)
        )
    };
    let mut s = format!(r#"<?xml version="1.0" encoding="UTF-8"?><office:document-styles {NS} office:version="1.3"><office:styles>"#);
    let _ = write!(s, r#"<style:default-style style:family="paragraph"><style:paragraph-properties style:writing-mode="page"/><style:text-properties fo:font-size="11pt" style:font-size-asian="11pt" style:font-size-complex="11pt"{language}/></style:default-style>"#);
    s.push_str(r#"<style:style style:name="Standard" style:family="paragraph" style:class="text"><style:paragraph-properties fo:margin-top="0pt" fo:margin-bottom="6pt"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Heading" style:family="paragraph" style:parent-style-name="Standard" style:next-style-name="Standard" style:class="text"><style:paragraph-properties fo:margin-top="12pt" fo:margin-bottom="6pt" fo:keep-with-next="always"/></style:style>"#);
    for (n, size, italic) in [(1, 20.0, false), (2, 16.0, false), (3, 14.0, false), (4, 12.0, false), (5, 12.0, true), (6, 11.0, true)] {
        s.push_str(&heading(n, size, italic));
    }
    s.push_str(r#"<style:style style:name="List_20_Paragraph" style:display-name="List Paragraph" style:family="paragraph" style:parent-style-name="Standard" style:class="list"><style:paragraph-properties fo:margin-top="0pt" fo:margin-bottom="2pt"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Table_20_Contents" style:display-name="Table Contents" style:family="paragraph" style:parent-style-name="Standard" style:class="extra"><style:paragraph-properties fo:margin-top="0pt" fo:margin-bottom="0pt"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Table_20_Heading" style:display-name="Table Heading" style:family="paragraph" style:parent-style-name="Table_20_Contents" style:class="extra"><style:text-properties fo:font-weight="bold" style:font-weight-complex="bold"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Footnote" style:family="paragraph" style:parent-style-name="Standard" style:class="extra"><style:paragraph-properties fo:margin-top="0pt" fo:margin-bottom="0pt"/><style:text-properties fo:font-size="9pt" style:font-size-complex="9pt"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Quotations" style:family="paragraph" style:parent-style-name="Standard" style:class="html"><style:paragraph-properties fo:margin-left="28pt" fo:margin-right="28pt" fo:border-left="1.5pt solid #c0c0c0" fo:padding-left="6pt"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Formula" style:family="paragraph" style:parent-style-name="Standard" style:class="extra"><style:paragraph-properties fo:text-align="center" fo:margin-top="6pt" fo:margin-bottom="6pt"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Picture_20_Center" style:display-name="Picture Center" style:family="paragraph" style:parent-style-name="Standard"><style:paragraph-properties fo:text-align="center"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Picture_20_Right" style:display-name="Picture Right" style:family="paragraph" style:parent-style-name="Standard"><style:paragraph-properties fo:text-align="end"/></style:style>"#);
    s.push_str(r#"<style:style style:name="Horizontal_20_Line" style:display-name="Horizontal Line" style:family="paragraph" style:parent-style-name="Standard" style:class="html"><style:paragraph-properties fo:margin-top="0pt" fo:margin-bottom="6pt" fo:border-bottom="0.75pt solid #808080" fo:padding="0pt"/><style:text-properties fo:font-size="4pt"/></style:style>"#);
    s.push_str(r#"<text:notes-configuration text:note-class="footnote" style:num-format="1" text:start-value="0" text:footnotes-position="page" text:start-numbering-at="document"/>"#);
    s.push_str("</office:styles><office:automatic-styles>");
    let orientation = if w > h { "landscape" } else { "portrait" };
    let _ = write!(
        s,
        r#"<style:page-layout style:name="pm1"><style:page-layout-properties fo:page-width="{}" fo:page-height="{}" style:print-orientation="{orientation}" fo:margin-top="{}" fo:margin-bottom="{}" fo:margin-left="{}" fo:margin-right="{}"/></style:page-layout>"#,
        pt(w),
        pt(h),
        margin(mt),
        margin(mb),
        margin(ml),
        margin(mr)
    );
    s.push_str(r#"</office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pm1"/></office:master-styles></office:document-styles>"#);
    s
}

/// Writes the document as an OpenDocument text file.
pub fn write_odt<W: Write + Seek>(out: W, layouts: &[PageLayout], meta: &DocMeta) -> anyhow::Result<()> {
    let mut odt = Odt::new(meta);
    odt.items(&items(layouts));
    let lang = super::html::language(layouts);
    let mut content = format!(r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {NS} office:version="1.3">"#);
    content.push_str(&odt.automatic_styles());
    content.push_str("<office:body><office:text>");
    if odt.out.is_empty() {
        content.push_str(r#"<text:p text:style-name="Standard"/>"#);
    }
    content.push_str(&odt.out);
    content.push_str("</office:text></office:body></office:document-content>");

    let mut meta_xml = format!(r#"<?xml version="1.0" encoding="UTF-8"?><office:document-meta {NS} office:version="1.3"><office:meta><meta:generator>pdf2word</meta:generator>"#);
    if let Some(t) = meta.title.as_deref().filter(|t| !t.trim().is_empty()) {
        let _ = write!(meta_xml, "<dc:title>{}</dc:title>", xml(t));
    }
    if let Some(a) = &meta.author {
        let _ = write!(meta_xml, "<meta:initial-creator>{}</meta:initial-creator><dc:creator>{}</dc:creator>", xml(a), xml(a));
    }
    if let Some(s) = &meta.subject {
        let _ = write!(meta_xml, "<dc:subject>{}</dc:subject>", xml(s));
    }
    if let Some(k) = &meta.keywords {
        for k in k.split([',', ';']).map(str::trim).filter(|k| !k.is_empty()) {
            let _ = write!(meta_xml, "<meta:keyword>{}</meta:keyword>", xml(k));
        }
    }
    if lang.len() == 2 {
        let _ = write!(meta_xml, "<dc:language>{lang}</dc:language>");
    }
    let _ = write!(meta_xml, "<meta:creation-date>{}</meta:creation-date></office:meta></office:document-meta>", super::now_iso().trim_end_matches('Z'));

    let mut manifest = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="application/vnd.oasis.opendocument.text"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="meta.xml" manifest:media-type="text/xml"/>"#,
    );
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, bytes) in &odt.pictures.files {
        let ext = name.rsplit('.').next().unwrap_or("png");
        let _ = write!(manifest, r#"<manifest:file-entry manifest:full-path="Pictures/{name}" manifest:media-type="{}"/>"#, super::mime(ext));
        files.push((format!("Pictures/{name}"), bytes.clone()));
    }
    for (i, f) in odt.formulas.iter().enumerate() {
        let dir = format!("Object {}", i + 1);
        let _ = write!(
            manifest,
            r#"<manifest:file-entry manifest:full-path="{dir}/" manifest:version="1.3" manifest:media-type="application/vnd.oasis.opendocument.formula"/><manifest:file-entry manifest:full-path="{dir}/content.xml" manifest:media-type="text/xml"/>"#
        );
        files.push((format!("{dir}/content.xml"), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{f}").into_bytes()));
    }
    manifest.push_str("</manifest:manifest>");
    files.insert(0, ("META-INF/manifest.xml".into(), manifest.into_bytes()));
    files.insert(1, ("content.xml".into(), content.into_bytes()));
    files.insert(2, ("styles.xml".into(), styles_xml(layouts.first(), &lang).into_bytes()));
    files.insert(3, ("meta.xml".into(), meta_xml.into_bytes()));
    super::write_package(out, Some("application/vnd.oasis.opendocument.text"), &files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TextStyle;

    fn level(format: NumFormat, text: &str) -> ListLevel {
        ListLevel { format, text: text.into(), start: 1, marker_style: TextStyle::default(), indent_left: 36.0, hanging: 18.0 }
    }

    #[test]
    fn list_levels_keep_their_marks() {
        let s = list_level_style(1, &level(NumFormat::Decimal, "%1."));
        assert!(s.contains(r#"style:num-format="1""#) && s.contains(r#"style:num-suffix=".""#) && !s.contains("num-prefix"), "{s}");
        let s = list_level_style(2, &level(NumFormat::LowerLetter, "(%2)"));
        assert!(s.contains(r#"style:num-prefix="(""#) && s.contains(r#"style:num-suffix=")""#), "{s}");
        let s = list_level_style(2, &level(NumFormat::Decimal, "%1.%2."));
        assert!(s.contains(r#"text:display-levels="2""#), "{s}");
        let s = list_level_style(1, &level(NumFormat::Hebrew, "%1."));
        assert!(s.contains("א, ב, ג"), "{s}");
        let s = list_level_style(1, &level(NumFormat::Bullet, "•"));
        assert!(s.contains(r#"text:bullet-char="•""#), "{s}");
    }
}
