//! Edit trials: a fixed set of everyday edits tried on a document, each on a
//! copy of its own, and scored with [`check_edits`] (did anything else on
//! the page change?) and by reading the result back (does it say what the
//! edit meant it to say?). Run over a corpus of real PDFs, this shows where
//! editing falls short.

use std::path::Path;
use std::time::Instant;

use super::{apply_edits, check_edits, document_status, page_mark_edits, page_text, CommentChange, MarkupKind, NewTextStyle, ObjPath, PageMarks, PageText, StyleChange, TextEdit, TextItem};

/// The outcome of one edit trial.
#[derive(Clone, Debug)]
pub struct EditTrial {
    /// What was tried ("replace-word", "paragraph" …).
    pub name: &'static str,
    pub page: usize,
    /// The edit was made (no error).
    pub ok: bool,
    pub error: String,
    /// [`check_edits`] score (100 = nothing else changed); 0 on error.
    pub score: f32,
    /// The page reads as the edit meant it to.
    pub text_ok: bool,
    pub seconds: f32,
    /// What went wrong, for the report.
    pub notes: Vec<String>,
}

impl EditTrial {
    /// Passed: made, read back as meant, and nothing else changed.
    pub fn passed(&self) -> bool {
        self.ok && self.text_ok && self.score >= 99.0
    }
}

/// Letters and digits only, lowercased: text compared this way does not
/// depend on how a PDF spaces or splits its runs.
fn squash(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfkc().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Right-to-left letters (Hebrew, Arabic and the like).
fn has_rtl(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF))
}

/// Every word of `want` is among `words` (as many times as it is wanted).
fn has_words(words: &[String], want: &str) -> bool {
    let mut left: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for w in words {
        *left.entry(w.clone()).or_default() += 1;
    }
    want.split_whitespace().map(squash).filter(|w| !w.is_empty()).all(|w| match left.get_mut(&w) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    })
}

/// The page's text squashed, and its words squashed.
fn page_squashed(pt: &PageText) -> (String, Vec<String>) {
    let items = pt.items.iter().filter(|i| !i.invisible);
    (items.clone().map(|i| squash(&i.text)).collect(), items.flat_map(|i| i.text.split_whitespace().map(squash).filter(|w| !w.is_empty()).collect::<Vec<_>>()).collect())
}

fn editable(i: &TextItem) -> bool {
    // Real words (not dot leaders or numbers), at a reading size.
    let words = i.text.split_whitespace().filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 2).count();
    !i.invisible && !i.outlined && words >= 2 && i.size >= 6.0 && i.size <= 40.0
}

/// The page to try edits on: the first of the first five with at least two
/// lines of plain text.
fn pick_page(input: &Path, password: Option<&str>, pdfium: Option<&Path>) -> Option<(usize, PageText)> {
    (0..5).find_map(|p| {
        let pt = page_text(input, password, p, pdfium).ok()?;
        (pt.items.iter().filter(|i| editable(i)).count() >= 2).then_some((p, pt))
    })
}

/// A word of the text to change: the longest one of letters only.
fn word_to_change(text: &str) -> Option<&str> {
    text.split_whitespace().filter(|w| w.chars().count() >= 4 && w.chars().all(char::is_alphabetic)).max_by_key(|w| w.chars().count())
}

/// `text` with its first `word` replaced by "edited" (or "changed").
fn with_word_changed(text: &str, word: &str) -> String {
    let new = if word.eq_ignore_ascii_case("edited") { "changed" } else { "edited" };
    text.replacen(word, new, 1)
}

/// Tries the edits on `input` (output files go in `work`), from the first
/// page with enough plain text. Empty when no page has.
pub fn edit_trials(input: &Path, password: Option<&str>, work: &Path, pdfium: Option<&Path>) -> anyhow::Result<Vec<EditTrial>> {
    std::fs::create_dir_all(work)?;
    let Some((page, pt)) = pick_page(input, password, pdfium) else { return Ok(Vec::new()) };
    // The line to edit: a middling one (not the title, not a footnote), and
    // a second one for edits that need another.
    let mut lines: Vec<&TextItem> = pt.items.iter().filter(|i| editable(i)).collect();
    lines.sort_by_key(|l| std::cmp::Reverse(l.text.len()));
    let line = lines[lines.len() / 3].clone();
    let other = lines.iter().find(|i| i.objects != line.objects).map(|i| (*i).clone()).unwrap_or_else(|| line.clone());
    let objects: Vec<ObjPath> = line.objects.clone();
    let word = word_to_change(&line.text).unwrap_or("text").to_string();
    let replaced = with_word_changed(&line.text, &word);
    let para = pt
        .paragraphs
        .iter()
        .filter(|p| p.lines >= 2 && p.items.iter().all(|i| pt.items.get(*i).is_some_and(|t| !t.invisible && !t.outlined)))
        .max_by_key(|p| p.lines);
    let (pw, ph) = (pt.width.max(1.0), pt.height.max(1.0));
    let lowest = pt.items.iter().map(|i| i.y + i.h).fold(0.0f32, f32::max);
    // PDF/A-1 has no transparency, so text is marked by underlining there.
    let pdfa1 = document_status(input, password).ok().and_then(|s| s.pdfa).is_some_and(|p| p.starts_with("PDF/A-1"));
    let mark = if pdfa1 { MarkupKind::Underline } else { MarkupKind::Highlight };

    // Checks of the edited page against the page before: None when it
    // reads as meant. Right-to-left runs come out in the order they are
    // drawn, so for them only the words are compared, not their order.
    type Expect = Box<dyn Fn(&(String, Vec<String>), &(String, Vec<String>)) -> Option<String>>;
    let contains = |want: String| -> Expect {
        Box::new(move |_before, after| {
            let found = if has_rtl(&want) { has_words(&after.1, &want) } else { after.0.contains(&squash(&want)) };
            (!found).then(|| format!("“{want}” is not on the page"))
        })
    };
    let mut plans: Vec<(&'static str, Vec<TextEdit>, Expect)> = vec![
        ("replace-word", vec![TextEdit::Replace { page, objects: objects.clone(), text: replaced.clone(), fit: false }], contains(replaced.clone())),
        ("longer-line", vec![TextEdit::Replace { page, objects: objects.clone(), text: format!("{} and more", line.text.trim_end()), fit: true }], contains(format!("{} and more", line.text.trim_end()))),
        ("bold", vec![TextEdit::Restyle { page, objects: objects.clone(), text: None, change: StyleChange { bold: Some(true), ..Default::default() }, fit: true }], contains(line.text.clone())),
        ("move", vec![TextEdit::Move { page, objects: objects.clone(), dx: 6.0 / pw, dy: 0.0 }], contains(line.text.clone())),
        ("delete", vec![TextEdit::Delete { page, objects: other.objects.clone() }], {
            let gone = squash(&other.text);
            Box::new(move |before, after| (before.0.matches(&gone).count() == after.0.matches(&gone).count()).then(|| "the deleted line is still there".to_string()))
        }),
        (
            "insert",
            vec![TextEdit::Insert {
                page,
                x: 72.0 / pw,
                y: (lowest + 12.0 / ph).min(1.0 - 40.0 / ph),
                text: "Inserted by the edit trial".into(),
                size: 10.0,
                color: [0, 0, 0],
                style: NewTextStyle::default(),
            }],
            contains("Inserted by the edit trial".into()),
        ),
        (
            "footer",
            page_mark_edits(page + 1, &PageMarks { footer: ["".into(), "".into(), "Trial page {page}".into()], margin: 14.0, pages: vec![page], first_number: page + 1, ..Default::default() }),
            contains(format!("Trial page {}", page + 1)),
        ),
        (
            "highlight",
            vec![TextEdit::Comment {
                page,
                change: CommentChange::Markup { kind: mark, boxes: vec![[line.x, line.y, line.w, line.h]], text: "Trial".into(), author: "Trial".into(), color: [255, 230, 0] },
            }],
            contains(line.text.clone()),
        ),
    ];
    if let Some(p) = para {
        let objs: Vec<ObjPath> = p.items.iter().filter_map(|i| pt.items.get(*i)).flat_map(|t| t.objects.clone()).collect();
        let w = word_to_change(&p.text).unwrap_or("text").to_string();
        let text = with_word_changed(&p.text, &w);
        let edit = TextEdit::Paragraph { page, objects: objs, text: text.clone(), fit: false, push_down: false, flow: false, spans: Vec::new(), format: Default::default() };
        plans.push(("paragraph", vec![edit], contains(text)));
    }

    let before = page_squashed(&pt);
    let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = Vec::new();
    for (name, edits, expect) in plans {
        let t0 = Instant::now();
        let file = work.join(format!("{stem}.{name}.pdf"));
        let mut trial = EditTrial { name, page, ok: false, error: String::new(), score: 0.0, text_ok: false, seconds: 0.0, notes: Vec::new() };
        match apply_edits(input, password, &edits, &file, pdfium) {
            Err(e) => trial.error = format!("{e:#}"),
            Ok(report) => {
                trial.ok = true;
                trial.notes.extend(report.notes.iter().cloned());
                match check_edits(input, &file, password, &edits, pdfium) {
                    Ok(q) => {
                        trial.score = q.score;
                        for p in &q.pages {
                            if !p.unexpected.is_empty() {
                                let at: Vec<String> = p.unexpected.iter().take(4).map(|r| format!("{:.0}%,{:.0}% {:.1}×{:.1}%", r[0] * 100.0, r[1] * 100.0, r[2] * 100.0, r[3] * 100.0)).collect();
                                trial.notes.push(format!("page {} also changed in {} place(s): {}", p.page + 1, p.unexpected.len(), at.join("; ")));
                            }
                            if !p.text_moved.is_empty() {
                                trial.notes.push(format!("text moved: {}", p.text_moved.join(" | ")));
                            }
                        }
                    }
                    Err(e) => trial.notes.push(format!("could not be checked: {e:#}")),
                }
                match page_text(&file, password, page, pdfium) {
                    Ok(after) => match expect(&before, &page_squashed(&after)) {
                        None => trial.text_ok = true,
                        Some(n) => trial.notes.push(n),
                    },
                    Err(e) => trial.notes.push(format!("the edited page cannot be read: {e:#}")),
                }
            }
        }
        trial.seconds = t0.elapsed().as_secs_f32();
        out.push(trial);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_chosen_and_changed() {
        assert_eq!(word_to_change("A quick red fox, 2024"), Some("quick"));
        assert_eq!(word_to_change("12 34 ab"), None);
        assert_eq!(with_word_changed("the quick fox", "quick"), "the edited fox");
        assert_eq!(with_word_changed("edited text", "edited"), "changed text");
        assert_eq!(squash("Héllo, World 2!"), "hélloworld2");
        // Arabic presentation forms read as the plain letters.
        assert_eq!(squash("\u{FED3}\u{FEF2}"), squash("\u{0641}\u{064A}"));
        let words: Vec<String> = ["and", "more", "היא"].iter().map(|w| squash(w)).collect();
        assert!(has_words(&words, "היא and more"));
        assert!(!has_words(&words, "היא and more more"));
    }
}
