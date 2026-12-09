//! A web page (HTML5, written as well-formed XHTML) and an EPUB 3 e-book
//! made of such pages.

use std::fmt::Write as _;
use std::io::{Seek, Write};

use super::{box_paragraph, is_empty, items, mathml, mime, ordered, table_grid, xml, Item, Pictures};
use crate::docx::DocMeta;
use crate::model::{Align, Block, ControlKind, Inline, Joiner, NumFormat, PageLayout, Paragraph, Picture, Table, TextStyle, VertAlign};

/// How pictures and notes are referred to.
pub(crate) struct Target {
    /// Pictures inside the page (data: URLs) rather than files.
    pub inline_pictures: bool,
    /// Folder of the picture files, with its slash ("images/").
    pub picture_dir: String,
    /// The page the notes are on ("" for the same page).
    pub notes_page: String,
}

pub(crate) struct Html<'a> {
    meta: &'a DocMeta,
    target: Target,
    pub out: String,
    pub pictures: Pictures,
    /// Footnotes in the order they are first referred to.
    pub notes: Vec<usize>,
    /// Open lists: (list, ordered).
    lists: Vec<(usize, bool)>,
    /// Headings written: (level, id, text), for a table of contents.
    pub headings: Vec<(u8, String, String)>,
    /// The document has equations (EPUB marks such pages).
    pub has_math: bool,
    /// A heading is being written (its bold is the heading's own).
    in_heading: bool,
}

impl<'a> Html<'a> {
    pub fn new(meta: &'a DocMeta, target: Target) -> Self {
        Html { meta, target, out: String::new(), pictures: Pictures::default(), notes: Vec::new(), lists: Vec::new(), headings: Vec::new(), has_math: false, in_heading: false }
    }

    pub fn items(&mut self, items: &[Item]) {
        for it in items {
            match it {
                Item::PageStart => {}
                Item::Block(b) => self.block(b),
                Item::Floating(p) => {
                    self.close_lists();
                    self.picture(p)
                }
                Item::TextBox(t) => {
                    self.close_lists();
                    let p = box_paragraph(t);
                    if !is_empty(&p) {
                        self.out.push_str("<aside>");
                        self.paragraph(&p);
                        self.out.push_str("</aside>\n");
                    }
                }
            }
        }
        self.close_lists();
    }

    pub fn block(&mut self, b: &Block) {
        if !matches!(b, Block::Paragraph(p) if p.list.is_some()) {
            self.close_lists();
        }
        match b {
            Block::Paragraph(p) => {
                if p.list.is_some() {
                    self.list_item(p);
                } else if !is_empty(p) || !p.bookmarks.is_empty() {
                    self.paragraph(p);
                }
            }
            Block::Table(t) => self.table(t),
            Block::Picture(p) => self.picture(p),
            Block::Rule(_) => self.out.push_str("<hr/>\n"),
        }
    }

    fn close_lists(&mut self) {
        while let Some((_, ordered)) = self.lists.pop() {
            self.out.push_str(if ordered { "</li></ol>\n" } else { "</li></ul>\n" });
        }
    }

    /// A paragraph of a list: the lists open and close around it as its level asks.
    fn list_item(&mut self, p: &Paragraph) {
        let r = p.list.unwrap();
        let depth = r.level as usize + 1;
        while self.lists.len() > depth {
            let (_, o) = self.lists.pop().unwrap();
            self.out.push_str(if o { "</li></ol>\n" } else { "</li></ul>\n" });
        }
        if self.lists.len() == depth && self.lists.last().is_some_and(|(l, _)| *l != r.list) {
            let (_, o) = self.lists.pop().unwrap();
            self.out.push_str(if o { "</li></ol>\n" } else { "</li></ul>\n" });
        }
        if self.lists.len() == depth {
            self.out.push_str("</li>\n<li>");
        }
        while self.lists.len() < depth {
            let level = self.meta.structure.lists.get(r.list).and_then(|d| d.levels.get(self.lists.len()));
            let o = level.is_none_or(ordered);
            let mut open = String::from(if o { "<ol" } else { "<ul" });
            if let Some(l) = level.filter(|_| o) {
                match l.format {
                    NumFormat::LowerLetter => open.push_str(r#" type="a""#),
                    NumFormat::UpperLetter => open.push_str(r#" type="A""#),
                    NumFormat::LowerRoman => open.push_str(r#" type="i""#),
                    NumFormat::UpperRoman => open.push_str(r#" type="I""#),
                    NumFormat::Hebrew => open.push_str(r#" class="hebrew""#),
                    NumFormat::ArabicAlpha => open.push_str(r#" class="arabic""#),
                    _ => {}
                }
                if l.start != 1 {
                    let _ = write!(open, r#" start="{}""#, l.start);
                }
            }
            if p.rtl {
                open.push_str(r#" dir="rtl""#);
            }
            open.push_str("><li>");
            self.out.push_str(&open);
            self.lists.push((r.list, o));
        }
        for b in &p.bookmarks {
            let _ = write!(self.out, r#"<a id="{}"></a>"#, xml(b));
        }
        let body = self.inlines(&p.inlines, p.font_size);
        self.out.push_str(&body);
    }

    pub fn paragraph(&mut self, p: &Paragraph) {
        let display_math = p.inlines.iter().all(|i| matches!(i, Inline::Math(_) | Inline::SoftBreak(_))) && p.inlines.iter().any(|i| matches!(i, Inline::Math(_)));
        let tag = match p.heading {
            Some(h) => format!("h{}", h.clamp(1, 6)),
            None => "p".to_string(),
        };
        let mut attrs = String::new();
        let mut ids = p.bookmarks.iter();
        let id = match (ids.next(), p.heading) {
            (Some(b), _) => Some(b.clone()),
            (None, Some(_)) => Some(format!("h{}", self.headings.len() + 1)),
            _ => None,
        };
        if let Some(id) = &id {
            let _ = write!(attrs, r#" id="{}""#, xml(id));
        }
        let align = match p.align {
            Align::Center => Some("center"),
            Align::Right if !p.rtl => Some("right"),
            Align::Left if p.rtl => Some("left"),
            Align::Justify => Some("justify"),
            _ => None,
        };
        if let Some(a) = align {
            let _ = write!(attrs, r#" style="text-align:{a}""#);
        }
        if p.rtl {
            attrs.push_str(r#" dir="rtl""#);
        }
        let mut body = String::new();
        for b in ids {
            let _ = write!(body, r#"<a id="{}"></a>"#, xml(b));
        }
        if display_math {
            for i in &p.inlines {
                if let Inline::Math(m) = i {
                    self.has_math = true;
                    body.push_str(&mathml(m, true));
                }
            }
            let _ = writeln!(self.out, r#"<div class="equation"{attrs}>{body}</div>"#);
            return;
        }
        self.in_heading = p.heading.is_some();
        body.push_str(&self.inlines(&p.inlines, p.font_size));
        self.in_heading = false;
        if let (Some(h), Some(id)) = (p.heading, id) {
            self.headings.push((h, id, p.plain_text().trim().to_string()));
        }
        let _ = writeln!(self.out, "<{tag}{attrs}>{body}</{tag}>");
    }

    /// The text of a paragraph: runs of the same look and link together.
    pub fn inlines(&mut self, inlines: &[Inline], base: f32) -> String {
        let mut out = String::new();
        let mut link: Option<&str> = None;
        let mut run: Option<(String, String, String)> = None; // (open, close, text)
        let flush = |out: &mut String, run: &mut Option<(String, String, String)>| {
            if let Some((o, c, t)) = run.take() {
                // Spaces at the end go after the closing tags ("<sup>2</sup> and").
                let kept = t.trim_end_matches(' ');
                out.push_str(&o);
                out.push_str(kept);
                out.push_str(&c);
                out.push_str(&t[kept.len()..]);
            }
        };
        let all_links = super::links(inlines);
        for (k, i) in inlines.iter().enumerate() {
            let this_link = all_links[k];
            if this_link != link {
                flush(&mut out, &mut run);
                if link.is_some() {
                    out.push_str("</a>");
                }
                if let Some(l) = this_link {
                    let href = match l.strip_prefix('#') {
                        Some(anchor) if !self.target.notes_page.is_empty() => format!("#{anchor}"),
                        _ => l.to_string(),
                    };
                    let _ = write!(out, r#"<a href="{}">"#, xml(&href));
                }
                link = this_link;
            }
            match i {
                Inline::Text { text, style, .. } => {
                    let (o, c) = style_tags(style, base, self.in_heading);
                    match &mut run {
                        Some((ro, _, t)) if *ro == o => t.push_str(&xml(text)),
                        _ => {
                            flush(&mut out, &mut run);
                            run = Some((o, c, xml(text)));
                        }
                    }
                }
                Inline::Tab => match &mut run {
                    Some((_, _, t)) => t.push(' '),
                    None => out.push(' '),
                },
                Inline::SoftBreak(Joiner::Space) => match &mut run {
                    Some((_, _, t)) => t.push(' '),
                    None => out.push(' '),
                },
                Inline::SoftBreak(_) | Inline::FieldBegin(_) | Inline::FieldEnd => {}
                Inline::LineBreak => {
                    flush(&mut out, &mut run);
                    out.push_str("<br/>");
                }
                Inline::Math(m) => {
                    flush(&mut out, &mut run);
                    self.has_math = true;
                    out.push_str(&mathml(m, false));
                }
                Inline::Field { text, style, .. } => {
                    flush(&mut out, &mut run);
                    let (o, c) = style_tags(style, base, self.in_heading);
                    let _ = write!(out, "{o}{}{c}", xml(text));
                }
                Inline::FootnoteRef(n) => {
                    flush(&mut out, &mut run);
                    let k = match self.notes.iter().position(|x| x == n) {
                        Some(k) => k,
                        None => {
                            self.notes.push(*n);
                            self.notes.len() - 1
                        }
                    };
                    let _ = write!(out, r##"<sup><a class="noteref" id="noteref{}" href="{}#note{}">{}</a></sup>"##, k + 1, self.target.notes_page, k + 1, k + 1);
                }
                Inline::Control { control, .. } => {
                    flush(&mut out, &mut run);
                    let v = match &control.kind {
                        ControlKind::Text { value, .. } => value.clone(),
                        ControlKind::Check { checked } => if *checked { "☒" } else { "☐" }.to_string(),
                        ControlKind::Dropdown { value, .. } => value.clone(),
                    };
                    let _ = write!(out, r#"<span class="field">{}</span>"#, xml(&v));
                }
            }
        }
        flush(&mut out, &mut run);
        if link.is_some() {
            out.push_str("</a>");
        }
        out.trim_end().to_string()
    }

    pub fn table(&mut self, t: &Table) {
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
        let grid = table_grid(t);
        self.out.push_str(if t.bidi { "<table dir=\"rtl\">\n" } else { "<table>\n" });
        for (ri, row) in t.rows.iter().enumerate() {
            let head = ri < t.header_rows;
            if ri == 0 && head {
                self.out.push_str("<thead>\n");
            }
            if ri == t.header_rows && t.header_rows > 0 {
                self.out.push_str("<tbody>\n");
            }
            self.out.push_str("<tr>");
            for &(ci, _, span, rows) in &grid[ri] {
                let cell = &row.cells[ci];
                let tag = if head { "th" } else { "td" };
                let mut attrs = String::new();
                if span > 1 {
                    let _ = write!(attrs, r#" colspan="{span}""#);
                }
                if rows > 1 {
                    let _ = write!(attrs, r#" rowspan="{rows}""#);
                }
                if let Some(bg) = cell.shading {
                    let _ = write!(attrs, r##" style="background:#{}""##, bg.hex());
                }
                let body = self.cell(&cell.blocks);
                let _ = write!(self.out, "<{tag}{attrs}>{body}</{tag}>");
            }
            self.out.push_str("</tr>\n");
            if ri + 1 == t.header_rows {
                self.out.push_str("</thead>\n");
            }
        }
        if t.header_rows > 0 && t.rows.len() > t.header_rows {
            self.out.push_str("</tbody>\n");
        }
        self.out.push_str("</table>\n");
    }

    /// A cell: one paragraph as its text, more as blocks.
    fn cell(&mut self, blocks: &[Block]) -> String {
        if let [Block::Paragraph(p)] = blocks {
            if p.list.is_none() && p.heading.is_none() {
                return self.inlines(&p.inlines, p.font_size);
            }
        }
        let saved = std::mem::take(&mut self.out);
        let lists = std::mem::take(&mut self.lists);
        for b in blocks {
            self.block(b);
        }
        self.close_lists();
        self.lists = lists;
        std::mem::replace(&mut self.out, saved).trim_end().to_string()
    }

    pub fn picture(&mut self, p: &Picture) {
        let src = if self.target.inline_pictures {
            format!("data:{};base64,{}", mime(p.data.ext), super::base64(&p.data.bytes))
        } else {
            format!("{}{}", self.target.picture_dir, self.pictures.name(&p.data))
        };
        let alt = p.alt.as_deref().unwrap_or("");
        let style = match p.align {
            Align::Center => r#" style="text-align:center""#,
            Align::Right => r#" style="text-align:right""#,
            _ => "",
        };
        // CSS pixels: 96 per inch.
        let _ = writeln!(
            self.out,
            r#"<figure{style}><img src="{}" alt="{}" width="{}" height="{}"/></figure>"#,
            xml(&src),
            xml(alt),
            (p.width * 4.0 / 3.0).round().max(1.0),
            (p.height * 4.0 / 3.0).round().max(1.0)
        );
    }

    /// The footnotes referred to so far, as a numbered list.
    pub fn notes_section(&mut self, back_page: &str) -> String {
        let notes = self.notes.clone();
        let mut s = String::new();
        if notes.is_empty() {
            return s;
        }
        s.push_str("<section class=\"footnotes\" role=\"doc-endnotes\">\n<hr/>\n<ol>\n");
        for (k, n) in notes.iter().enumerate() {
            let Some(note) = self.meta.structure.footnotes.get(*n) else { continue };
            let body = self.cell(&note.blocks);
            let _ = writeln!(s, r##"<li id="note{}">{body} <a href="{back_page}#noteref{}">↩</a></li>"##, k + 1, k + 1);
        }
        s.push_str("</ol>\n</section>\n");
        s
    }
}

/// The tags around a run of text in a given look: bold, italic, underline,
/// strike-through, raised or lowered, monospace, and (as CSS) colour,
/// highlight, small capitals and a size that differs from the paragraph's.
fn style_tags(s: &TextStyle, base: f32, heading: bool) -> (String, String) {
    let mut open = String::new();
    let mut close = Vec::new();
    let mut tag = |open: &mut String, t: &str, attrs: String| {
        let _ = write!(open, "<{t}{attrs}>");
        close.push(format!("</{t}>"));
    };
    if s.generic == crate::model::Generic::Mono {
        tag(&mut open, "code", String::new());
    }
    if s.bold && !heading {
        tag(&mut open, "strong", String::new());
    }
    if s.italic {
        tag(&mut open, "em", String::new());
    }
    if s.underline {
        tag(&mut open, "u", String::new());
    }
    if s.strike {
        tag(&mut open, "s", String::new());
    }
    match s.vert {
        VertAlign::Superscript => tag(&mut open, "sup", String::new()),
        VertAlign::Subscript => tag(&mut open, "sub", String::new()),
        _ => {}
    }
    let mut css = Vec::new();
    if s.color != crate::model::Rgb::BLACK {
        css.push(format!("color:#{}", s.color.hex()));
    }
    if let Some(h) = s.highlight {
        css.push(format!("background:#{}", h.hex()));
    }
    if s.small_caps {
        css.push("font-variant:small-caps".to_string());
    }
    if base > 0.0 && s.size > 0.0 && s.vert == VertAlign::Baseline && (s.size / base - 1.0).abs() > 0.15 {
        css.push(format!("font-size:{:.2}em", s.size / base));
    }
    if !css.is_empty() {
        tag(&mut open, "span", format!(r#" style="{}""#, css.join(";")));
    }
    close.reverse();
    (open, close.concat())
}

const CSS: &str = "body{max-width:46em;margin:2em auto;padding:0 1em;font-family:Georgia,'Times New Roman',serif;line-height:1.45}\n\
table{border-collapse:collapse;margin:1em 0}\ntd,th{border:1px solid #999;padding:.25em .5em;vertical-align:top}\n\
th{background:#f2f2f2}\nfigure{margin:1em 0}\nimg{max-width:100%;height:auto}\naside{border-left:3px solid #ccc;padding-left:.8em;color:#444}\n\
.equation{margin:.8em 0;text-align:center}\n.footnotes{font-size:.9em}\n.field{border-bottom:1px solid #888}\n\
ol.hebrew{list-style-type:hebrew}\n\
@counter-style arabic-letters{system:alphabetic;symbols:'\\0623' '\\0628' '\\062A' '\\062B' '\\062C' '\\062D' '\\062E' '\\062F' '\\0630' '\\0631' '\\0632' '\\0633' '\\0634' '\\0635' '\\0636' '\\0637' '\\0638' '\\0639' '\\063A' '\\0641' '\\0642' '\\0643' '\\0644' '\\0645' '\\0646' '\\0647' '\\0648' '\\064A';suffix:'. '}\n\
ol.arabic{list-style-type:arabic-letters}\n";

fn title_of(meta: &DocMeta, layouts: &[PageLayout]) -> String {
    meta.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| {
        // The first heading, else "Document".
        layouts
            .iter()
            .flat_map(|l| &l.blocks)
            .find_map(|b| match b {
                Block::Paragraph(p) if p.heading.is_some() => Some(p.plain_text().trim().to_string()),
                _ => None,
            })
            .unwrap_or_else(|| "Document".into())
    })
}

/// The document's language, from the PDF or guessed from its text.
pub(crate) fn language(layouts: &[PageLayout]) -> String {
    let mut text = String::new();
    'outer: for l in layouts {
        for b in &l.blocks {
            if let Block::Paragraph(p) = b {
                text.push_str(&p.plain_text());
                text.push(' ');
                if text.len() > 4000 {
                    break 'outer;
                }
            }
        }
    }
    let Some(info) = whatlang::detect(&text).filter(|i| i.is_reliable()) else { return "und".into() };
    // Two-letter codes where there is one (BCP 47 takes the three-letter ones too).
    let code = info.lang().code();
    let two = [
        ("eng", "en"), ("deu", "de"), ("fra", "fr"), ("spa", "es"), ("ita", "it"), ("por", "pt"), ("nld", "nl"), ("rus", "ru"), ("ara", "ar"), ("heb", "he"),
        ("jpn", "ja"), ("cmn", "zh"), ("kor", "ko"), ("pol", "pl"), ("tur", "tr"), ("swe", "sv"), ("dan", "da"), ("nob", "nb"), ("fin", "fi"), ("ces", "cs"),
        ("ell", "el"), ("hin", "hi"), ("ukr", "uk"), ("hun", "hu"), ("ron", "ro"), ("vie", "vi"), ("ind", "id"), ("tha", "th"), ("pes", "fa"), ("bul", "bg"),
    ];
    two.iter().find(|(a, _)| *a == code).map(|(_, b)| b.to_string()).unwrap_or_else(|| code.to_string())
}

/// Writes the document as one web page: pictures inside it, notes at the end.
pub fn write_html<W: Write>(out: &mut W, layouts: &[PageLayout], meta: &DocMeta) -> anyhow::Result<()> {
    let mut h = Html::new(meta, Target { inline_pictures: true, picture_dir: String::new(), notes_page: String::new() });
    h.items(&items(layouts));
    let notes = h.notes_section("");
    let title = title_of(meta, layouts);
    let lang = language(layouts);
    let mut head = String::new();
    let _ = write!(head, "<!DOCTYPE html>\n<html lang=\"{lang}\">\n<head>\n<meta charset=\"utf-8\"/>\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>\n<meta name=\"generator\" content=\"pdf2word\"/>\n<title>{}</title>\n", xml(&title));
    if let Some(a) = &meta.author {
        let _ = writeln!(head, "<meta name=\"author\" content=\"{}\"/>", xml(a));
    }
    let _ = write!(head, "<style>\n{CSS}</style>\n</head>\n<body>\n");
    out.write_all(head.as_bytes())?;
    out.write_all(h.out.as_bytes())?;
    out.write_all(notes.as_bytes())?;
    out.write_all(b"</body>\n</html>\n")?;
    Ok(())
}

/// Writes the document as an EPUB 3 e-book: a chapter at each top-level
/// heading, a table of contents from the headings, pictures as files and
/// the notes on a page of their own.
pub fn write_epub<W: Write + Seek>(out: W, layouts: &[PageLayout], meta: &DocMeta) -> anyhow::Result<()> {
    let all = items(layouts);
    // Chapters start at each top-level heading (the text before the first
    // one is a chapter of its own when there is any).
    let top = all.iter().filter_map(|i| if let Item::Block(Block::Paragraph(p)) = i { p.heading } else { None }).min().unwrap_or(1);
    let mut chapters: Vec<Vec<Item>> = vec![Vec::new()];
    for it in all {
        let starts = matches!(it, Item::Block(Block::Paragraph(p)) if p.heading == Some(top));
        let has_text = chapters.last().is_some_and(|c| c.iter().any(|i| !matches!(i, Item::PageStart)));
        if starts && has_text {
            chapters.push(Vec::new());
        }
        chapters.last_mut().unwrap().push(it);
    }
    let title = title_of(meta, layouts);
    let lang = language(layouts);
    let mut h = Html::new(meta, Target { inline_pictures: false, picture_dir: "images/".into(), notes_page: "notes.xhtml".into() });
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut manifest = String::new();
    let mut spine = String::new();
    let mut toc: Vec<(u8, String, String)> = Vec::new();
    let page = |title: &str, body: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"{lang}\" xml:lang=\"{lang}\">\n<head>\n<meta charset=\"utf-8\"/>\n<title>{}</title>\n<link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>\n</head>\n<body>\n{body}</body>\n</html>\n",
            xml(title)
        )
    };
    for (i, chapter) in chapters.iter().enumerate() {
        h.out.clear();
        h.has_math = false;
        let before = h.headings.len();
        h.items(chapter);
        if h.out.trim().is_empty() {
            continue;
        }
        let name = format!("chapter{}.xhtml", i + 1);
        for (level, id, text) in &h.headings[before..] {
            toc.push((*level, format!("{name}#{id}"), text.clone()));
        }
        let heading = h.headings[before..].first().map(|x| x.2.clone()).unwrap_or_else(|| title.clone());
        files.push((format!("OEBPS/{name}"), page(&heading, &h.out).into_bytes()));
        let props = if h.has_math { r#" properties="mathml""# } else { "" };
        let _ = writeln!(manifest, r#"<item id="c{}" href="{name}" media-type="application/xhtml+xml"{props}/>"#, i + 1);
        let _ = writeln!(spine, r#"<itemref idref="c{}"/>"#, i + 1);
    }
    if files.is_empty() {
        files.push(("OEBPS/chapter1.xhtml".into(), page(&title, "<p></p>\n").into_bytes()));
        manifest.push_str("<item id=\"c1\" href=\"chapter1.xhtml\" media-type=\"application/xhtml+xml\"/>\n");
        spine.push_str("<itemref idref=\"c1\"/>\n");
    }
    link_chapters(&mut files);
    if !h.notes.is_empty() {
        h.has_math = false;
        // The way back goes to the chapter of each reference: find it.
        let notes_body = h.notes_section("");
        let mut body = String::from("<h1>Notes</h1>\n");
        // Each back link names the chapter that holds its reference.
        let mut fixed = notes_body.clone();
        for k in 1..=h.notes.len() {
            let anchor = format!("id=\"noteref{k}\"");
            if let Some((name, _)) = files.iter().find(|(_, b)| std::str::from_utf8(b).is_ok_and(|s| s.contains(&anchor))) {
                let file = name.trim_start_matches("OEBPS/");
                fixed = fixed.replace(&format!("href=\"#noteref{k}\""), &format!("href=\"{file}#noteref{k}\""));
            }
        }
        body.push_str(&fixed);
        files.push(("OEBPS/notes.xhtml".into(), page("Notes", &body).into_bytes()));
        let props = if h.has_math { r#" properties="mathml""# } else { "" };
        let _ = writeln!(manifest, r#"<item id="notes" href="notes.xhtml" media-type="application/xhtml+xml"{props}/>"#);
        spine.push_str("<itemref idref=\"notes\" linear=\"no\"/>\n");
        toc.push((top, "notes.xhtml".into(), "Notes".into()));
    }
    for (k, (name, bytes)) in h.pictures.files.iter().enumerate() {
        let ext = name.rsplit('.').next().unwrap_or("png");
        let _ = writeln!(manifest, r#"<item id="img{}" href="images/{name}" media-type="{}"/>"#, k + 1, mime(ext));
        files.push((format!("OEBPS/images/{name}"), bytes.clone()));
    }
    // The table of contents: the headings, nested by level.
    let mut nav = String::from("<nav epub:type=\"toc\" id=\"toc\">\n<h1>Contents</h1>\n");
    if toc.is_empty() {
        toc.push((1, "chapter1.xhtml".into(), title.clone()));
    }
    let base = toc.iter().map(|t| t.0).min().unwrap_or(1);
    let mut depth = 0usize;
    for (level, href, text) in &toc {
        let d = (*level - base) as usize + 1;
        if d > depth {
            for _ in depth..d {
                nav.push_str("<ol>\n<li>");
            }
        } else {
            nav.push_str("</li>\n");
            for _ in d..depth {
                nav.push_str("</ol>\n</li>\n");
            }
            nav.push_str("<li>");
        }
        depth = d;
        let text = if text.is_empty() { "—" } else { text.as_str() };
        let _ = write!(nav, r#"<a href="{}">{}</a>"#, xml(href), xml(text));
    }
    for _ in 0..depth {
        nav.push_str("</li>\n</ol>\n");
    }
    nav.push_str("</nav>\n");
    files.push(("OEBPS/nav.xhtml".into(), page("Contents", &nav).into_bytes()));
    files.push(("OEBPS/style.css".into(), CSS.as_bytes().to_vec()));
    // A stable identifier: from the title and the size of the text.
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in title.bytes().chain(files.iter().map(|f| f.1.len() as u8)) {
        hash = (hash ^ b as u64).wrapping_mul(0x100000001b3);
    }
    let uuid = format!("{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}", hash >> 32, (hash >> 16) & 0xffff, hash & 0xfff, (hash >> 20) & 0xfff, hash.rotate_left(17) & 0xffff_ffff_ffff);
    let mut opf = String::new();
    let _ = write!(
        opf,
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"uid\" xml:lang=\"{lang}\">\n<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n<dc:identifier id=\"uid\">urn:uuid:{uuid}</dc:identifier>\n<dc:title>{}</dc:title>\n<dc:language>{lang}</dc:language>\n",
        xml(&title)
    );
    if let Some(a) = &meta.author {
        let _ = writeln!(opf, "<dc:creator>{}</dc:creator>", xml(a));
    }
    if let Some(s) = &meta.subject {
        let _ = writeln!(opf, "<dc:description>{}</dc:description>", xml(s));
    }
    let _ = write!(
        opf,
        "<meta property=\"dcterms:modified\">{}</meta>\n</metadata>\n<manifest>\n<item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n<item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>\n{manifest}</manifest>\n<spine>\n{spine}</spine>\n</package>\n",
        super::now_iso()
    );
    files.push(("OEBPS/content.opf".into(), opf.into_bytes()));
    let container = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n<rootfiles>\n<rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/>\n</rootfiles>\n</container>\n";
    files.insert(0, ("META-INF/container.xml".into(), container.as_bytes().to_vec()));
    super::write_package(out, Some("application/epub+zip"), &files)
}

/// The `id`s a page defines.
fn ids_of(page: &str) -> std::collections::HashSet<&str> {
    let mut ids = std::collections::HashSet::new();
    let mut rest = page;
    while let Some(k) = rest.find(" id=\"") {
        rest = &rest[k + 5..];
        if let Some(e) = rest.find('"') {
            ids.insert(&rest[..e]);
            rest = &rest[e..];
        }
    }
    ids
}

/// Links within the document (`#anchor`) that point into another chapter
/// name that chapter's page.
fn link_chapters(files: &mut [(String, Vec<u8>)]) {
    let pages: Vec<(String, String)> = files.iter().map(|(n, b)| (n.trim_start_matches("OEBPS/").to_string(), String::from_utf8_lossy(b).into_owned())).collect();
    let owner: std::collections::HashMap<String, String> = pages.iter().flat_map(|(n, p)| ids_of(p).into_iter().map(move |id| (id.to_string(), n.clone()))).collect();
    for (i, (name, page)) in pages.iter().enumerate() {
        if !page.contains("href=\"#") {
            continue;
        }
        let mut out = String::with_capacity(page.len());
        let mut rest = page.as_str();
        while let Some(k) = rest.find("href=\"#") {
            out.push_str(&rest[..k + 6]);
            rest = &rest[k + 6..];
            let end = rest[1..].find('"').map(|e| e + 1).unwrap_or(rest.len());
            let id = &rest[1..end];
            if let Some(file) = owner.get(id).filter(|f| *f != name) {
                out.push_str(file);
            }
        }
        out.push_str(rest);
        files[i].1 = out.into_bytes();
    }
}
