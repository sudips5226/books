//! Comparing two PDFs: which words were added, removed or changed on each
//! page (with where they are), which pages were added or removed, and where
//! pictures or drawings changed. The changes can be written into a copy of
//! the newer PDF as comments.

use std::path::Path;

use anyhow::anyhow;
use pdfium_render::prelude::*;

use super::quality::{boxes, diff};
use super::{apply_edits, document_status, page_text, CommentChange, MarkupKind, PageText, TextEdit};

/// What changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Text only in the newer PDF.
    Inserted,
    /// Text only in the older PDF.
    Deleted,
    /// Text that reads differently.
    Replaced,
    /// Lines that read the same but moved.
    Moved,
    /// A picture, drawing or the look of the page changed (not its words).
    Graphics,
    /// A whole page only in the newer PDF.
    PageAdded,
    /// A whole page only in the older PDF.
    PageRemoved,
}

/// One change.
#[derive(Clone, Debug)]
pub struct Change {
    pub kind: ChangeKind,
    pub old_text: String,
    pub new_text: String,
    /// Where it is on the older and the newer page (fractions of the shown
    /// page, one box per line). Removed text has, on the newer page, the box
    /// of the word it was next to, so it can be pointed at.
    pub old_boxes: Vec<[f32; 4]>,
    pub new_boxes: Vec<[f32; 4]>,
}

/// The changes between a page of the older PDF and its page in the newer one.
#[derive(Clone, Debug)]
pub struct PageComparison {
    /// Page numbers (from 0); `None` when the page is only in the other PDF.
    pub old_page: Option<usize>,
    pub new_page: Option<usize>,
    pub changes: Vec<Change>,
}

/// The changes between two PDFs.
#[derive(Clone, Debug, Default)]
pub struct Comparison {
    pub old_pages: usize,
    pub new_pages: usize,
    /// Every page of both, in order (also those without changes).
    pub pages: Vec<PageComparison>,
}

impl Comparison {
    pub fn change_count(&self) -> usize {
        self.pages.iter().map(|p| p.changes.len()).sum()
    }

    /// The changes as text, page by page.
    pub fn report(&self) -> String {
        let n = self.change_count();
        let mut s = format!("{n} change{}\n", if n == 1 { "" } else { "s" });
        let short = |t: &str| {
            let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
            if t.chars().count() > 200 {
                format!("{}…", t.chars().take(200).collect::<String>())
            } else {
                t
            }
        };
        for p in self.pages.iter().filter(|p| !p.changes.is_empty()) {
            let page = match (p.old_page, p.new_page) {
                (Some(a), Some(b)) if a == b => format!("Page {}", b + 1),
                (Some(a), Some(b)) => format!("Page {} (was {})", b + 1, a + 1),
                (None, Some(b)) => format!("Page {} (new)", b + 1),
                (Some(a), None) => format!("Old page {} (removed)", a + 1),
                (None, None) => continue,
            };
            s.push_str(&format!("\n{page}\n"));
            for c in &p.changes {
                let line = match c.kind {
                    ChangeKind::Inserted => format!("+ added: “{}”", short(&c.new_text)),
                    ChangeKind::Deleted => format!("− removed: “{}”", short(&c.old_text)),
                    ChangeKind::Replaced => format!("~ “{}” → “{}”", short(&c.old_text), short(&c.new_text)),
                    ChangeKind::Moved => format!("↕ moved: “{}”", short(&c.new_text)),
                    ChangeKind::Graphics => "▢ a picture or drawing changed".to_string(),
                    ChangeKind::PageAdded => "+ page added".to_string(),
                    ChangeKind::PageRemoved => "− page removed".to_string(),
                };
                s.push_str(&format!("  {line}\n"));
            }
        }
        s
    }
}

/// A word with its box.
#[derive(Clone, Debug)]
struct Word {
    text: String,
    rect: [f32; 4],
    /// The line (run) it is on, to give one box per line.
    line: usize,
    /// The rest of a word hyphenated at the end of its line, on the next.
    rest: Option<([f32; 4], usize)>,
}

/// A line of text and its words.
struct Line {
    key: String,
    words: Vec<Word>,
    rect: [f32; 4],
    paragraph: usize,
}

/// Joins words hyphenated at the end of a line with their rest on the
/// next, so that text rewrapped differently compares equal.
fn join_hyphenated(lines: &mut [Line]) {
    for i in 1..lines.len() {
        if lines[i].paragraph != lines[i - 1].paragraph {
            continue;
        }
        let Some(last) = lines[i - 1].words.last() else { continue };
        let Some(first) = lines[i].words.first() else { continue };
        let t: Vec<char> = last.text.chars().collect();
        let hyphen = t.len() >= 2 && matches!(t[t.len() - 1], '-' | '\u{2010}' | '\u{AD}') && t[t.len() - 2].is_alphabetic();
        if !hyphen || !first.text.chars().next().is_some_and(char::is_lowercase) {
            continue;
        }
        let rest = lines[i].words.remove(0);
        let last = lines[i - 1].words.last_mut().expect("a last word");
        last.text = format!("{}{}", &last.text[..last.text.len() - t[t.len() - 1].len_utf8()], rest.text);
        last.rest = Some((rest.rect, rest.line));
    }
    for l in lines.iter_mut() {
        l.key = l.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    }
}

/// The page's lines in reading order (paragraph by paragraph), each split
/// into words with boxes shared out by their characters.
fn lines_of(pt: &PageText) -> Vec<Line> {
    let mut order: Vec<usize> = pt.paragraphs.iter().flat_map(|p| p.items.iter().copied()).collect();
    let mut seen = vec![false; pt.items.len()];
    order.retain(|i| *i < seen.len() && !std::mem::replace(&mut seen[*i], true));
    order.extend((0..pt.items.len()).filter(|i| !seen[*i]));
    let mut out = Vec::new();
    for i in order {
        let it = &pt.items[i];
        let chars: Vec<char> = it.text.chars().collect();
        let n = chars.len().max(1) as f32;
        let mut words = Vec::new();
        let mut k = 0;
        while k < chars.len() {
            if chars[k].is_whitespace() {
                k += 1;
                continue;
            }
            let start = k;
            while k < chars.len() && !chars[k].is_whitespace() {
                k += 1;
            }
            let (a, b) = (start as f32 / n, k as f32 / n);
            // Right-to-left runs start at the right.
            let (x0, x1) = if it.rtl { (1.0 - b, 1.0 - a) } else { (a, b) };
            words.push(Word { text: chars[start..k].iter().collect(), rect: [it.x + it.w * x0, it.y, it.w * (x1 - x0), it.h], line: out.len(), rest: None });
        }
        if !words.is_empty() {
            out.push(Line { key: String::new(), words, rect: [it.x, it.y, it.w, it.h], paragraph: it.paragraph });
        }
    }
    join_hyphenated(&mut out);
    out
}

/// Longest-common-subsequence alignment of `a` and `b`: pairs of matching
/// indices, in order.
fn lcs<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    // Common start and end first (most pages change little).
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut out: Vec<(usize, usize)> = (0..pre).map(|i| (i, i)).collect();
    if !ma.is_empty() && !mb.is_empty() {
        let (n, m) = (ma.len(), mb.len());
        if n.saturating_mul(m) <= 25_000_000 {
            let mut t = vec![0u32; (n + 1) * (m + 1)];
            for i in (0..n).rev() {
                for j in (0..m).rev() {
                    t[i * (m + 1) + j] = if ma[i] == mb[j] { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
                }
            }
            let (mut i, mut j) = (0, 0);
            while i < n && j < m {
                if ma[i] == mb[j] {
                    out.push((pre + i, pre + j));
                    i += 1;
                    j += 1;
                } else if t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1] {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        }
    }
    out.extend((0..suf).map(|k| (a.len() - suf + k, b.len() - suf + k)));
    out
}

/// One box per line for words `ws`.
fn line_boxes(ws: &[&Word]) -> Vec<[f32; 4]> {
    let mut out: Vec<(usize, [f32; 4])> = Vec::new();
    for (line, rect) in ws.iter().flat_map(|w| std::iter::once((w.line, w.rect)).chain(w.rest.map(|(r, l)| (l, r)))) {
        match out.iter_mut().find(|(l, _)| *l == line) {
            Some((_, r)) => *r = union(r, &rect),
            None => out.push((line, rect)),
        }
    }
    out.into_iter().map(|(_, r)| r).collect()
}

fn union(a: &[f32; 4], b: &[f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

/// Lines that read the same in both but moved by more than 2 points
/// (`size`: the page in points), consecutive ones moved alike together.
fn moved_lines(old: &[Line], new: &[Line], pairs: &[(usize, usize)], size: (f32, f32)) -> Vec<Change> {
    let mut out: Vec<(Change, (f32, f32), usize)> = Vec::new();
    for &(a, b) in pairs {
        let (ra, rb) = (old[a].rect, new[b].rect);
        let d = ((rb[0] - ra[0]) * size.0, (rb[1] - ra[1]) * size.1);
        if d.0.abs() <= 2.0 && d.1.abs() <= 2.0 {
            continue;
        }
        if let Some((c, dd, last)) = out.last_mut() {
            if *last + 1 == b && (dd.0 - d.0).abs() <= 1.0 && (dd.1 - d.1).abs() <= 1.0 {
                c.old_text.push(' ');
                c.old_text.push_str(&old[a].key);
                c.new_text = c.old_text.clone();
                c.old_boxes.push(ra);
                c.new_boxes.push(rb);
                *last = b;
                continue;
            }
        }
        out.push((Change { kind: ChangeKind::Moved, old_text: old[a].key.clone(), new_text: old[a].key.clone(), old_boxes: vec![ra], new_boxes: vec![rb] }, d, b));
    }
    out.into_iter().map(|(c, _, _)| c).collect()
}

/// The word changes between two pages (`size`: the newer page in points).
fn text_changes(old: &[Line], new: &[Line], size: (f32, f32)) -> Vec<Change> {
    let ow: Vec<&Word> = old.iter().flat_map(|l| l.words.iter()).collect();
    let nw: Vec<&Word> = new.iter().flat_map(|l| l.words.iter()).collect();
    // Lines first, then the words of the stretches between equal lines.
    let ok: Vec<&str> = old.iter().map(|l| l.key.as_str()).collect();
    let nk: Vec<&str> = new.iter().map(|l| l.key.as_str()).collect();
    let line_pairs = lcs(&ok, &nk);
    let start = |lines: &[Line], i: usize| lines[..i].iter().map(|l| l.words.len()).sum::<usize>();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let (mut pa, mut pb) = (0usize, 0usize);
    let mut gaps = Vec::new();
    for &(a, b) in line_pairs.iter().chain(std::iter::once(&(old.len(), new.len()))) {
        let (wa, wb) = (start(old, a), start(new, b));
        let (ga, gb) = (start(old, pa), start(new, pb));
        if wa > ga || wb > gb {
            gaps.push((ga, wa, gb, wb));
        }
        if a < old.len() && b < new.len() {
            for k in 0..old[a].words.len() {
                pairs.push((wa + k, wb + k));
            }
        }
        (pa, pb) = (a + 1, b + 1);
    }
    for (a0, a1, b0, b1) in gaps {
        let ta: Vec<&str> = ow[a0..a1].iter().map(|w| w.text.as_str()).collect();
        let tb: Vec<&str> = nw[b0..b1].iter().map(|w| w.text.as_str()).collect();
        pairs.extend(lcs(&ta, &tb).into_iter().map(|(i, j)| (a0 + i, b0 + j)));
    }
    pairs.sort_unstable();
    // Runs of unmatched words between matches are the changes.
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    for &(a, b) in pairs.iter().chain(std::iter::once(&(ow.len(), nw.len()))) {
        if a > i || b > j {
            let gone: Vec<&Word> = ow[i..a.max(i)].to_vec();
            let came: Vec<&Word> = nw[j..b.max(j)].to_vec();
            let kind = match (gone.is_empty(), came.is_empty()) {
                (false, false) => ChangeKind::Replaced,
                (false, true) => ChangeKind::Deleted,
                _ => ChangeKind::Inserted,
            };
            let text = |ws: &[&Word]| ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            // Only the spacing differs (words run together on a tight line).
            // (or hyphenation at a line end: "Na- tional" and "National").
            let joined = |ws: &[&Word]| ws.iter().map(|w| w.text.strip_suffix('-').filter(|t| t.chars().last().is_some_and(char::is_alphabetic)).unwrap_or(&w.text)).collect::<String>();
            if kind == ChangeKind::Replaced && joined(&gone) == joined(&came) {
                (i, j) = (a + 1, b + 1);
                continue;
            }
            // Removed words point at the word that now follows them (or the one before).
            let anchor = || nw.get(b).or_else(|| b.checked_sub(1).and_then(|k| nw.get(k))).map(|w| vec![w.rect]).unwrap_or_default();
            out.push(Change {
                kind,
                old_text: text(&gone),
                new_text: text(&came),
                old_boxes: line_boxes(&gone),
                new_boxes: if came.is_empty() { anchor() } else { line_boxes(&came) },
            });
        }
        (i, j) = (a + 1, b + 1);
    }
    out.extend(moved_lines(old, new, &line_pairs, size));
    // In reading order on the newer page.
    let at = |c: &Change| c.new_boxes.first().map_or((f32::MAX, 0.0), |r| (r[1], r[0]));
    out.sort_by(|x, y| at(x).partial_cmp(&at(y)).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn words_of(lines: &[Line]) -> std::collections::HashSet<&str> {
    lines.iter().flat_map(|l| l.words.iter().map(|w| w.text.as_str())).collect()
}

/// How alike two pages' words are (0..1).
fn similarity(a: &[Line], b: &[Line]) -> f32 {
    let (wa, wb) = (words_of(a), words_of(b));
    if wa.is_empty() && wb.is_empty() {
        return 0.5;
    }
    let common = wa.intersection(&wb).count() as f32;
    common / (wa.len() + wb.len()) as f32 * 2.0
}

/// Pairs the pages of the two PDFs (in order; a page may have no pair).
fn align_pages(old: &[Vec<Line>], new: &[Vec<Line>]) -> Vec<(Option<usize>, Option<usize>)> {
    let (n, m) = (old.len(), new.len());
    // The same number of pages: page by page.
    if n == m {
        return (0..n).map(|i| (Some(i), Some(i))).collect();
    }
    let sim: Vec<Vec<f32>> = old.iter().map(|a| new.iter().map(|b| similarity(a, b)).collect()).collect();
    let mut t = vec![vec![0f32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let pair = if sim[i][j] >= 0.3 { sim[i][j] + t[i + 1][j + 1] } else { f32::MIN };
            t[i][j] = pair.max(t[i + 1][j]).max(t[i][j + 1]);
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n || j < m {
        if i < n && j < m && sim[i][j] >= 0.3 && (t[i][j] - (sim[i][j] + t[i + 1][j + 1])).abs() < 1e-6 {
            out.push((Some(i), Some(j)));
            i += 1;
            j += 1;
        } else if i < n && (j == m || t[i][j] == t[i + 1][j]) {
            out.push((Some(i), None));
            i += 1;
        } else {
            out.push((None, Some(j)));
            j += 1;
        }
    }
    out
}

/// Where the rendered pages differ outside their text.
fn graphics_changes(pa: &PdfPage, pb: &PdfPage, ta: &PageText, tb: &PageText) -> anyhow::Result<Vec<[f32; 4]>> {
    let (ra, rb) = (crate::extract::PageTransform::new(pa), crate::extract::PageTransform::new(pb));
    let scale = 1.0;
    let (ia, ib) = (ra.render_with(pa, scale, false)?.to_rgba8(), rb.render_with(pb, scale, false)?.to_rgba8());
    let cell = 6;
    let Some((cw, ch, cells)) = diff(&ia, &ib, cell) else {
        // Another page size: the whole page.
        return Ok(vec![[0.0, 0.0, 1.0, 1.0]]);
    };
    let near_text = |x: f32, y: f32| {
        ta.items.iter().chain(&tb.items).any(|i| x >= i.x - 0.01 && x <= i.x + i.w + 0.01 && y >= i.y - 0.005 && y <= i.y + i.h + 0.005)
    };
    let rest: Vec<(u32, u32)> = cells.iter().filter(|c| !near_text((c.0 as f32 + 0.5) / cw as f32, (c.1 as f32 + 0.5) / ch as f32)).map(|c| (c.0, c.1)).collect();
    // Specks of a cell or two are antialiasing.
    Ok(boxes(&rest, cw, ch).into_iter().filter(|b| b[2] * cw as f32 * b[3] * ch as f32 > 2.5).collect())
}

fn page_count(f: &Path, pw: Option<&str>, pdfium_path: Option<&Path>) -> anyhow::Result<usize> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let d = pdfium.load_pdf_from_file(f, pw).map_err(|e| anyhow!("could not open {}: {e}", f.display()))?;
    Ok(d.pages().len() as usize)
}

/// Compares `old` with `new`.
pub fn compare_pdfs(old: &Path, old_password: Option<&str>, new: &Path, new_password: Option<&str>, pdfium_path: Option<&Path>) -> anyhow::Result<Comparison> {
    let (n, m) = (page_count(old, old_password, pdfium_path)?, page_count(new, new_password, pdfium_path)?);
    let ta: Vec<PageText> = (0..n).map(|p| page_text(old, old_password, p, pdfium_path)).collect::<anyhow::Result<_>>()?;
    let tb: Vec<PageText> = (0..m).map(|p| page_text(new, new_password, p, pdfium_path)).collect::<anyhow::Result<_>>()?;
    let la: Vec<Vec<Line>> = ta.iter().map(lines_of).collect();
    let lb: Vec<Vec<Line>> = tb.iter().map(lines_of).collect();
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let da = pdfium.load_pdf_from_file(old, old_password).map_err(|e| anyhow!("could not open {}: {e}", old.display()))?;
    let db = pdfium.load_pdf_from_file(new, new_password).map_err(|e| anyhow!("could not open {}: {e}", new.display()))?;
    let mut out = Comparison { old_pages: n, new_pages: m, pages: Vec::new() };
    for (a, b) in align_pages(&la, &lb) {
        let mut changes = Vec::new();
        match (a, b) {
            (Some(a), Some(b)) => {
                changes = text_changes(&la[a], &lb[b], (tb[b].width, tb[b].height));
                let pa = da.pages().get(a as PdfPageIndex)?;
                let pb = db.pages().get(b as PdfPageIndex)?;
                for r in graphics_changes(&pa, &pb, &ta[a], &tb[b])? {
                    changes.push(Change { kind: ChangeKind::Graphics, old_text: String::new(), new_text: String::new(), old_boxes: vec![r], new_boxes: vec![r] });
                }
            }
            (None, Some(b)) => {
                let text = lb[b].iter().map(|l| l.key.as_str()).collect::<Vec<_>>().join(" ");
                changes.push(Change { kind: ChangeKind::PageAdded, old_text: String::new(), new_text: text, old_boxes: Vec::new(), new_boxes: vec![[0.0, 0.0, 1.0, 1.0]] });
            }
            (Some(a), None) => {
                let text = la[a].iter().map(|l| l.key.as_str()).collect::<Vec<_>>().join(" ");
                changes.push(Change { kind: ChangeKind::PageRemoved, old_text: text, new_text: String::new(), old_boxes: vec![[0.0, 0.0, 1.0, 1.0]], new_boxes: Vec::new() });
            }
            (None, None) => {}
        }
        out.pages.push(PageComparison { old_page: a, new_page: b, changes });
    }
    Ok(out)
}

/// Writes a copy of `new` with the changes of `cmp` (from [`compare_pdfs`])
/// as comments: added and changed text highlighted (what it was in the
/// comment), removed text and other changes as notes.
pub fn mark_changes(new: &Path, password: Option<&str>, cmp: &Comparison, output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<usize> {
    let pdfa1 = document_status(new, password).ok().and_then(|s| s.pdfa).is_some_and(|p| p.starts_with("PDF/A-1"));
    let mark = if pdfa1 { MarkupKind::Underline } else { MarkupKind::Highlight };
    let author = "Compare".to_string();
    let short = |t: &str| {
        let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.chars().count() > 500 {
            format!("{}…", t.chars().take(500).collect::<String>())
        } else {
            t
        }
    };
    let mut edits = Vec::new();
    // Notes for removed pages go on the page now where they were.
    let mut last_new = 0;
    for p in &cmp.pages {
        let page = p.new_page.unwrap_or(last_new);
        if let Some(b) = p.new_page {
            last_new = b;
        }
        if cmp.new_pages == 0 {
            break;
        }
        let note = |at: Option<&[f32; 4]>, text: String| {
            let (x, y) = at.map(|r| ((r[0] + r[2]).min(0.96), (r[1] - 0.02).max(0.0))).unwrap_or((0.03, 0.03));
            TextEdit::Comment { page, change: CommentChange::Note { x, y, text, author: author.clone(), color: [255, 120, 120] } }
        };
        for c in &p.changes {
            match c.kind {
                ChangeKind::Inserted => edits.push(TextEdit::Comment {
                    page,
                    change: CommentChange::Markup { kind: mark, boxes: c.new_boxes.clone(), text: format!("Added: {}", short(&c.new_text)), author: author.clone(), color: [120, 230, 120] },
                }),
                ChangeKind::Replaced => edits.push(TextEdit::Comment {
                    page,
                    change: CommentChange::Markup { kind: mark, boxes: c.new_boxes.clone(), text: format!("Was: {}", short(&c.old_text)), author: author.clone(), color: [255, 200, 80] },
                }),
                ChangeKind::Deleted => edits.push(note(c.new_boxes.first(), format!("Removed: {}", short(&c.old_text)))),
                ChangeKind::Moved => edits.push(note(c.new_boxes.first(), format!("Moved: {}", short(&c.new_text)))),
                ChangeKind::Graphics => edits.push(note(c.new_boxes.first(), "A picture or drawing changed here".to_string())),
                ChangeKind::PageAdded => edits.push(note(None, "This page is new".to_string())),
                ChangeKind::PageRemoved => edits.push(note(None, format!("Page {} of the older file was removed here", p.old_page.map(|a| a + 1).unwrap_or(0)))),
            }
        }
    }
    let n = edits.len();
    if n == 0 {
        std::fs::copy(new, output)?;
        return Ok(0);
    }
    apply_edits(new, password, &edits, output, pdfium_path)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f32, f32) = (600.0, 800.0);

    fn line(words: &str, i: usize) -> Line {
        let ws: Vec<Word> = words.split_whitespace().enumerate().map(|(k, w)| Word { text: w.into(), rect: [k as f32 * 0.1, i as f32 * 0.05, 0.08, 0.04], line: i, rest: None }).collect();
        let n = ws.len() as f32;
        Line { key: words.into(), words: ws, rect: [0.0, i as f32 * 0.05, n * 0.1 - 0.02, 0.04], paragraph: 0 }
    }

    #[test]
    fn words_are_diffed_across_rewrapped_lines() {
        let old = vec![line("The quick brown fox", 0), line("jumps over the dog", 1), line("Nothing else", 2)];
        let new = vec![line("The quick red fox jumps", 0), line("over the lazy dog", 1), line("Nothing else", 2)];
        let ch = text_changes(&old, &new, SIZE);
        let got: Vec<(ChangeKind, &str, &str)> = ch.iter().map(|c| (c.kind, c.old_text.as_str(), c.new_text.as_str())).collect();
        assert_eq!(got, vec![(ChangeKind::Replaced, "brown", "red"), (ChangeKind::Inserted, "", "lazy")]);
        // A removed word points at the word after it.
        let new = vec![line("The quick fox", 0), line("jumps over the dog", 1), line("Nothing else", 2)];
        let ch = text_changes(&old, &new, SIZE);
        assert_eq!(ch.len(), 1);
        assert_eq!((ch[0].kind, ch[0].old_text.as_str()), (ChangeKind::Deleted, "brown"));
        assert_eq!(ch[0].new_boxes, vec![[0.2, 0.0, 0.08, 0.04]]);
        // Words run together are not a change.
        let new = vec![line("The quickbrown fox", 0), line("jumps over the dog", 1), line("Nothing else", 2)];
        assert!(text_changes(&old, &new, SIZE).is_empty());
        let new = vec![line("The qui- ck brown fox", 0), line("jumps over the dog", 1), line("Nothing else", 2)];
        assert!(text_changes(&old, &new, SIZE).is_empty());
    }

    #[test]
    fn hyphenated_and_moved_lines() {
        let old = vec![line("an al-", 0), line("ternative way", 1), line("Last line", 2)];
        let mut new = vec![line("an alternative", 0), line("way", 1), line("Last line", 2)];
        for l in new.iter_mut().skip(2) {
            l.rect[1] += 0.01;
        }
        let mut old = old;
        join_hyphenated(&mut old);
        join_hyphenated(&mut new);
        assert_eq!(old[0].key, "an alternative");
        assert_eq!(old[0].words[1].rest.map(|r| r.1), Some(1));
        let ch = text_changes(&old, &new, SIZE);
        assert_eq!(ch.len(), 1, "{ch:?}");
        assert_eq!((ch[0].kind, ch[0].new_text.as_str()), (ChangeKind::Moved, "Last line"));
        // "one--" or a capital after the hyphen is not joined.
        let mut l = vec![line("one-", 0), line("Two", 1)];
        join_hyphenated(&mut l);
        assert_eq!(l[0].key, "one-");
    }

    #[test]
    fn pages_are_paired_when_one_is_added() {
        let p = |s: &str| vec![line(s, 0)];
        let old = vec![p("alpha beta gamma"), p("delta epsilon zeta"), p("eta theta iota")];
        let new = vec![p("alpha beta gamma"), p("a brand new page"), p("delta epsilon zeta"), p("eta theta iota")];
        assert_eq!(align_pages(&old, &new), vec![(Some(0), Some(0)), (None, Some(1)), (Some(1), Some(2)), (Some(2), Some(3))]);
    }
}
