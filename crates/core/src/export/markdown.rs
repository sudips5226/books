//! Markdown (CommonMark with the GitHub table, strike-through and footnote
//! extensions; equations in `$…$` as LaTeX).

use std::fmt::Write as _;
use std::io::Write;

use super::html::{Html, Target};
use super::{box_paragraph, is_empty, items, latex, ordered, Item};
use crate::docx::DocMeta;
use crate::model::{Block, ControlKind, Generic, Inline, Joiner, PageLayout, Paragraph, Picture, Table, TextStyle, VertAlign};

/// The marks Markdown can show on a run of text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    Bold,
    Italic,
    Strike,
    Sup,
    Sub,
}

impl Mark {
    fn open(self) -> &'static str {
        match self {
            Mark::Bold => "**",
            Mark::Italic => "*",
            Mark::Strike => "~~",
            Mark::Sup => "<sup>",
            Mark::Sub => "<sub>",
        }
    }
    fn close(self) -> &'static str {
        match self {
            Mark::Bold => "**",
            Mark::Italic => "*",
            Mark::Strike => "~~",
            Mark::Sup => "</sup>",
            Mark::Sub => "</sub>",
        }
    }
}

fn marks(s: &TextStyle) -> Vec<Mark> {
    let mut m = Vec::new();
    if s.bold {
        m.push(Mark::Bold);
    }
    if s.italic {
        m.push(Mark::Italic);
    }
    if s.strike {
        m.push(Mark::Strike);
    }
    match s.vert {
        VertAlign::Superscript => m.push(Mark::Sup),
        VertAlign::Subscript => m.push(Mark::Sub),
        _ => {}
    }
    m
}

/// Text with the characters Markdown would read as markup escaped.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '$' | '~' | '|' => {
                out.push('\\');
                out.push(c);
            }
            // An entity (`&amp;`) would be read as the character it names.
            '&' if chars.get(i + 1).is_some_and(|n| n.is_ascii_alphanumeric() || *n == '#') => out.push_str("\\&"),
            c => out.push(c),
        }
    }
    out
}

/// A line that would start a heading, quote, list or rule is escaped.
fn escape_line_start(line: &str) -> String {
    let t = line.trim_start();
    if t.starts_with(['#', '>', '+', '-', '=']) {
        return format!("\\{t}");
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 10 && t[digits..].starts_with(['.', ')']) {
        return format!("{}\\{}", &t[..digits], &t[digits..]);
    }
    t.to_string()
}

/// A run of code: backticks around it, more of them when it has some.
fn code(text: &str) -> String {
    let mut ticks = 1;
    while text.contains(&"`".repeat(ticks)) {
        ticks += 1;
    }
    let fence = "`".repeat(ticks);
    let pad = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// A link target, as Markdown takes it.
fn destination(url: &str) -> String {
    let mut s = String::new();
    for c in url.chars() {
        match c {
            ' ' => s.push_str("%20"),
            '(' => s.push_str("%28"),
            ')' => s.push_str("%29"),
            '<' => s.push_str("%3C"),
            '>' => s.push_str("%3E"),
            c => s.push(c),
        }
    }
    s
}

/// An open list: its marker kind, the next number and where its items' text starts.
struct OpenList {
    list: usize,
    ordered: bool,
    number: u32,
    /// Column of the list's markers.
    col: usize,
    /// Column of the text of its latest item.
    content: usize,
}

struct Md<'a> {
    meta: &'a DocMeta,
    out: String,
    lists: Vec<OpenList>,
    /// Footnotes in the order they are first referred to.
    notes: Vec<usize>,
    /// Tables Markdown cannot hold are written as HTML; its pictures are
    /// shared with the rest of the document.
    html: Html<'a>,
    folder: String,
    /// A heading is being written (its bold is the heading's own).
    heading: bool,
}

impl<'a> Md<'a> {
    /// Starts a new block: a blank line after what came before.
    fn gap(&mut self) {
        if self.out.is_empty() {
            return;
        }
        while !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    fn close_lists(&mut self) {
        if !self.lists.is_empty() {
            self.lists.clear();
            self.gap();
        }
    }

    fn items(&mut self, items: &[Item]) {
        for it in items {
            match it {
                Item::PageStart => {}
                Item::Block(b) => self.block(b),
                Item::Floating(p) => {
                    self.close_lists();
                    self.gap();
                    let s = self.picture(p);
                    self.out.push_str(&s);
                    self.out.push('\n');
                }
                Item::TextBox(t) => {
                    self.close_lists();
                    let p = box_paragraph(t);
                    if !is_empty(&p) {
                        self.gap();
                        let text = self.inlines(&p.inlines, false);
                        for line in text.lines() {
                            let _ = writeln!(self.out, "> {}", escape_line_start(line));
                        }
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
            Block::Paragraph(p) => self.paragraph(p),
            Block::Table(t) => self.table(t),
            Block::Picture(p) => {
                self.gap();
                let s = self.picture(p);
                self.out.push_str(&s);
                self.out.push('\n');
            }
            Block::Rule(_) => {
                self.gap();
                self.out.push_str("---\n");
            }
        }
    }

    /// Anchors for the paragraph's bookmarks (targets of links within the document).
    fn anchors(p: &Paragraph) -> String {
        p.bookmarks.iter().map(|b| format!(r#"<a id="{}"></a>"#, super::xml(b))).collect()
    }

    fn paragraph(&mut self, p: &Paragraph) {
        if is_empty(p) {
            return;
        }
        self.gap();
        let display = p.inlines.iter().all(|i| matches!(i, Inline::Math(_) | Inline::SoftBreak(_))) && p.inlines.iter().any(|i| matches!(i, Inline::Math(_)));
        if display {
            for i in &p.inlines {
                if let Inline::Math(m) = i {
                    let _ = writeln!(self.out, "$$\n{}\n$$", latex(m).trim());
                }
            }
            return;
        }
        self.heading = p.heading.is_some();
        let text = self.inlines(&p.inlines, false);
        self.heading = false;
        match p.heading {
            Some(h) => {
                let text = text.replace("\\\n", " ");
                let _ = writeln!(self.out, "{} {}{}", "#".repeat(h.clamp(1, 6) as usize), Self::anchors(p), text.trim());
            }
            None => {
                let lines: Vec<String> = text.split('\n').map(escape_line_start).collect();
                let _ = writeln!(self.out, "{}{}", Self::anchors(p), lines.join("\n"));
            }
        }
    }

    fn list_item(&mut self, p: &Paragraph) {
        let r = p.list.unwrap();
        let depth = r.level as usize + 1;
        if self.lists.is_empty() {
            self.gap();
        }
        while self.lists.len() > depth {
            self.lists.pop();
        }
        if self.lists.len() == depth && self.lists.last().is_some_and(|l| l.list != r.list) {
            self.lists.pop();
        }
        while self.lists.len() < depth {
            let level = self.meta.structure.lists.get(r.list).and_then(|d| d.levels.get(self.lists.len()));
            let col = self.lists.last().map(|l| l.content).unwrap_or(0);
            self.lists.push(OpenList { list: r.list, ordered: level.is_none_or(ordered), number: level.map(|l| l.start).unwrap_or(1), col, content: col + 2 });
        }
        let text = self.inlines(&p.inlines, false);
        let top = self.lists.last_mut().unwrap();
        let marker = if top.ordered { format!("{}.", top.number) } else { "-".to_string() };
        top.number += 1;
        top.content = top.col + marker.len() + 1;
        let (col, content) = (top.col, top.content);
        let body = text.split('\n').map(escape_line_start).collect::<Vec<_>>().join(&format!("\n{}", " ".repeat(content)));
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        let _ = writeln!(self.out, "{}{marker} {}{body}", " ".repeat(col), Self::anchors(p));
    }

    /// The text of a paragraph, its marks opened and closed as the runs
    /// change. In a table cell, line breaks are `<br>`.
    fn inlines(&mut self, inlines: &[Inline], in_cell: bool) -> String {
        let mut out = String::new();
        let mut open: Vec<Mark> = Vec::new();
        let mut link: Option<&str> = None;
        // Space waiting to be written after the marks that close before it.
        let mut space = String::new();
        let heading = self.heading;
        let marks = |s: &TextStyle| marks(s).into_iter().filter(|m| !(heading && *m == Mark::Bold)).collect::<Vec<_>>();
        let close_all = |out: &mut String, open: &mut Vec<Mark>| {
            while let Some(m) = open.pop() {
                out.push_str(m.close());
            }
        };
        let set_marks = |out: &mut String, open: &mut Vec<Mark>, space: &mut String, want: &[Mark]| {
            while open.iter().any(|m| !want.contains(m)) {
                out.push_str(open.pop().unwrap().close());
            }
            out.push_str(space);
            space.clear();
            for m in want {
                if !open.contains(m) {
                    out.push_str(m.open());
                    open.push(*m);
                }
            }
        };
        let all_links = super::links(inlines);
        for (k, i) in inlines.iter().enumerate() {
            let this_link = all_links[k];
            if this_link != link {
                close_all(&mut out, &mut open);
                if let Some(l) = link {
                    let _ = write!(out, "]({})", destination(l));
                }
                out.push_str(&space);
                space.clear();
                if this_link.is_some() {
                    out.push('[');
                }
                link = this_link;
            }
            let text_run = |out: &mut String, open: &mut Vec<Mark>, space: &mut String, text: &str, style: &TextStyle| {
                let core = text.trim();
                if core.is_empty() {
                    if !text.is_empty() {
                        space.push(' ');
                    }
                    return;
                }
                if text.starts_with(char::is_whitespace) {
                    space.push(' ');
                }
                if space.len() > 1 {
                    space.truncate(1);
                }
                if style.generic == Generic::Mono {
                    let want: Vec<Mark> = marks(style).into_iter().filter(|m| !matches!(m, Mark::Sup | Mark::Sub)).collect();
                    set_marks(out, open, space, &want);
                    out.push_str(&code(core));
                } else {
                    set_marks(out, open, space, &marks(style));
                    out.push_str(&escape(core));
                }
                if text.ends_with(char::is_whitespace) {
                    space.push(' ');
                }
            };
            match i {
                Inline::Text { text, style, .. } | Inline::Field { text, style, .. } => text_run(&mut out, &mut open, &mut space, text, style),
                Inline::Tab | Inline::SoftBreak(Joiner::Space) => {
                    if space.is_empty() {
                        space.push(' ');
                    }
                }
                Inline::SoftBreak(_) | Inline::FieldBegin(_) | Inline::FieldEnd => {}
                Inline::LineBreak => {
                    space.clear();
                    out.push_str(if in_cell { "<br>" } else { "\\\n" });
                }
                Inline::Math(m) => {
                    let keep: Vec<Mark> = open.clone();
                    set_marks(&mut out, &mut open, &mut space, &keep);
                    let _ = write!(out, "${}$", latex(m).trim());
                }
                Inline::FootnoteRef(n) => {
                    let k = match self.notes.iter().position(|x| x == n) {
                        Some(k) => k,
                        None => {
                            self.notes.push(*n);
                            self.notes.len() - 1
                        }
                    };
                    let keep: Vec<Mark> = open.clone();
                    set_marks(&mut out, &mut open, &mut space, &keep);
                    let _ = write!(out, "[^{}]", k + 1);
                }
                Inline::Control { control, style } => {
                    let v = match &control.kind {
                        ControlKind::Text { value, .. } | ControlKind::Dropdown { value, .. } => value.clone(),
                        ControlKind::Check { checked } => if *checked { "☒" } else { "☐" }.to_string(),
                    };
                    text_run(&mut out, &mut open, &mut space, &v, style);
                }
            }
        }
        close_all(&mut out, &mut open);
        if let Some(l) = link {
            let _ = write!(out, "]({})", destination(l));
        }
        out.trim().to_string()
    }

    /// Whether a table fits Markdown's: no merged cells, one paragraph or
    /// none in each cell, and a first row that can be its header.
    fn simple(t: &Table) -> bool {
        t.rows.len() > 1
            && t.rows.iter().all(|r| {
                r.cells.iter().all(|c| {
                    c.col_span <= 1
                        && !c.v_merge_start
                        && !c.v_merge_continue
                        && match c.blocks.as_slice() {
                            [] => true,
                            [Block::Paragraph(p)] => p.list.is_none() && p.heading.is_none(),
                            _ => false,
                        }
                })
            })
            && t.header_rows <= 1
    }

    fn table(&mut self, t: &Table) {
        self.gap();
        if !Self::simple(t) {
            // HTML, which Markdown lets through.
            self.html.out.clear();
            self.html.table(t);
            let s = std::mem::take(&mut self.html.out);
            self.out.push_str(&s);
            return;
        }
        let cols = t.rows.iter().map(|r| r.cells.len()).max().unwrap_or(1);
        for (ri, row) in t.rows.iter().enumerate() {
            let mut cells: Vec<String> = row
                .cells
                .iter()
                .map(|c| match c.blocks.as_slice() {
                    [Block::Paragraph(p)] => self.inlines(&p.inlines, true),
                    _ => String::new(),
                })
                .collect();
            cells.resize(cols, String::new());
            let _ = writeln!(self.out, "| {} |", cells.join(" | "));
            if ri == 0 {
                let _ = writeln!(self.out, "|{}", "---|".repeat(cols));
            }
        }
    }

    fn picture(&mut self, p: &Picture) -> String {
        let name = self.html.pictures.name(&p.data);
        let alt = p.alt.as_deref().unwrap_or("").replace(['\n', '\r'], " ");
        format!("![{}]({}/{})", escape(&alt), destination(&self.folder), name)
    }

    /// The notes referred to, as footnote definitions.
    fn notes(&mut self) {
        let mut k = 0;
        while k < self.notes.len() {
            let n = self.notes[k];
            k += 1;
            let Some(note) = self.meta.structure.footnotes.get(n) else { continue };
            let mut paras = Vec::new();
            for b in &note.blocks {
                if let Block::Paragraph(p) = b {
                    let t = self.inlines(&p.inlines, false);
                    if !t.is_empty() {
                        paras.push(t.replace('\n', "\n    "));
                    }
                } else {
                    let t = super::plain_blocks(std::slice::from_ref(b));
                    if !t.is_empty() {
                        paras.push(escape(&t).replace('\n', "\n    "));
                    }
                }
            }
            self.gap();
            let _ = writeln!(self.out, "[^{k}]: {}", paras.join("\n\n    "));
        }
    }
}

/// Writes the document as Markdown. Pictures are named as files in
/// `folder` (next to the Markdown file); they are returned to be written there.
pub fn write_markdown<W: Write>(out: &mut W, layouts: &[PageLayout], meta: &DocMeta, folder: &str) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    let html = Html::new(meta, Target { inline_pictures: false, picture_dir: format!("{}/", destination(folder)), notes_page: String::new() });
    let mut md = Md { meta, out: String::new(), lists: Vec::new(), notes: Vec::new(), html, folder: folder.to_string(), heading: false };
    md.items(&items(layouts));
    md.notes();
    let text = md.out.trim_end().to_string() + "\n";
    out.write_all(text.as_bytes())?;
    Ok(std::mem::take(&mut md.html.pictures.files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_characters_are_escaped() {
        assert_eq!(escape("a*b_c [x] $5 & 3 &amp;"), "a\\*b\\_c \\[x\\] \\$5 & 3 \\&amp;");
        assert_eq!(escape_line_start("# not a heading"), "\\# not a heading");
        assert_eq!(escape_line_start("1984. A year"), "1984\\. A year");
        assert_eq!(escape_line_start("12 apples"), "12 apples");
        assert_eq!(code("a`b"), "``a`b``");
        assert_eq!(destination("my files/image1.png"), "my%20files/image1.png");
    }
}
