//! Scanned pages: searchable and editable.
//!
//! Searchable: pages that are only a picture (no usable text) are rendered
//! and recognised; each word is written as invisible text (render mode 3)
//! over the word in the picture, stretched to its width, so the page can be
//! searched, selected and copied and is read aloud, while it looks exactly
//! as before: the scan is not touched. The words are set in an installed
//! font with their Unicode values, so copied text is right in any script.
//!
//! Editable: [`scanned_text`] gives the recognised lines of a page with
//! their style and exact (slanted) box, and [`super::TextEdit::ScanText`]
//! rewrites one: the ink of the old letters is taken out of the picture
//! (only the ink: the paper around and between them stays as scanned), and
//! the new text is written along the line in the recognised style.

use std::path::{Path, PathBuf};

use anyhow::anyhow;
use pdfium_render::prelude::*;

use super::{apply_edits, TextEdit, TextItem};

/// A word of an invisible text layer.
#[derive(Clone, Debug, PartialEq)]
pub struct HiddenWord {
    pub text: String,
    /// Where its baseline starts, fractions of the displayed page.
    pub x: f32,
    pub y: f32,
    /// The length of its text (without a space at its end) along the
    /// baseline and its font size, in points.
    pub width: f32,
    pub size: f32,
    /// The baseline's direction in degrees, counter-clockwise.
    pub angle: f32,
}

/// What [`make_searchable`] does.
#[derive(Clone, Debug)]
pub struct SearchableOptions {
    /// Tesseract languages ("eng+deu"), or "auto" to detect them.
    pub language: String,
    /// Where the Tesseract language data is (None: the usual places).
    pub tessdata: Option<PathBuf>,
    /// Resolution the pages are recognised at.
    pub dpi: f32,
    /// Pages to look at (0-based); None for all.
    pub pages: Option<Vec<usize>>,
    /// Recognise pages that are crooked, sideways or upside down upright.
    pub straighten: bool,
    /// OCR threads (None: one per processor, at most 8).
    pub threads: Option<usize>,
}

impl Default for SearchableOptions {
    fn default() -> Self {
        Self { language: "auto".into(), tessdata: None, dpi: 300.0, pages: None, straighten: true, threads: None }
    }
}

/// What [`make_searchable`] did.
#[derive(Clone, Debug, Default)]
pub struct SearchableReport {
    /// Pages (1-based) that got a text layer.
    pub pages: Vec<usize>,
    /// Pages (1-based) left as they were because they already have text.
    pub with_text: Vec<usize>,
    /// Scanned pages (1-based) where no text was found.
    pub empty: Vec<usize>,
    /// Words written.
    pub words: usize,
    /// The OCR language used.
    pub language: String,
    pub notes: Vec<String>,
}

/// Makes scanned pages searchable: an invisible text layer of the words
/// OCR finds, over the untouched scan. Pages that already have text are
/// left as they are. Writes `output` (an incremental update of `input`; a
/// copy when no page needs it). `progress` gets (pages done, pages to do).
pub fn make_searchable(input: &Path, password: Option<&str>, output: &Path, opts: &SearchableOptions, pdfium_path: Option<&Path>, progress: &mut dyn FnMut(usize, usize)) -> anyhow::Result<SearchableReport> {
    let mut report = SearchableReport::default();
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let n = document.pages().len() as usize;
    let selection: Vec<usize> = match &opts.pages {
        Some(p) => p.iter().copied().filter(|&i| i < n).collect(),
        None => (0..n).collect(),
    };
    // The pages that are pictures without text.
    let mut scanned = Vec::new();
    for &i in &selection {
        let page = document.pages().get(i as PdfPageIndex)?;
        let (_, stats) = crate::extract::extract_page(&document, &page, i, &crate::extract::ExtractOptions { extract_images: false, ..Default::default() })?;
        if stats.looks_scanned() {
            scanned.push(i);
        } else {
            report.with_text.push(i + 1);
        }
    }
    if scanned.is_empty() {
        report.notes.push(if selection.is_empty() { "No pages to look at.".into() } else { "No scanned pages without text: nothing to do.".into() });
        std::fs::copy(input, output)?;
        return Ok(report);
    }
    progress(0, scanned.len());
    let mut settings = crate::ocr::OcrSettings { language: opts.language.clone(), tessdata: opts.tessdata.clone(), ..Default::default() };
    let workers = opts.threads.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2)).clamp(1, 8).min(scanned.len());
    crate::ocr::limit_openmp_threads();

    struct Job {
        index: usize,
        img: image::DynamicImage,
        size: (f32, f32),
    }
    type Done = (usize, Result<Vec<HiddenWord>, String>, bool);
    let mut results: Vec<(usize, Vec<HiddenWord>)> = Vec::new();
    let mut failure: Option<String> = None;
    std::thread::scope(|scope| -> anyhow::Result<()> {
        let (job_tx, job_rx) = std::sync::mpsc::sync_channel::<Job>(workers);
        let job_rx = std::sync::Arc::new(std::sync::Mutex::new(job_rx));
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Done>();
        let mut spawned = false;
        let mut sent = 0;
        let mut finished = 0;
        let collect = |d: Done, results: &mut Vec<(usize, Vec<HiddenWord>)>, report: &mut SearchableReport, failure: &mut Option<String>| {
            match d.1 {
                Ok(words) => results.push((d.0, words)),
                Err(e) if d.2 => *failure = Some(e),
                Err(e) => report.notes.push(format!("Page {}: OCR failed: {e}", d.0 + 1)),
            }
        };
        for &index in &scanned {
            if failure.is_some() {
                break;
            }
            let page = document.pages().get(index as PdfPageIndex)?;
            let img = crate::extract::render_page(&page, opts.dpi)?;
            let tf = crate::extract::PageTransform::for_text(&page);
            if !spawned {
                if settings.language.trim().is_empty() || settings.language.eq_ignore_ascii_case("auto") {
                    let copts = crate::ConvertOptions { ocr: settings.clone(), ocr_dpi: opts.dpi, ..Default::default() };
                    let notes = &mut report.notes;
                    settings.language = crate::choose_language(&document, &selection, &img, &copts, &mut |m| notes.push(m));
                }
                report.language = settings.language.clone();
                for _ in 0..workers {
                    let rx = job_rx.clone();
                    let tx = done_tx.clone();
                    let settings = settings.clone();
                    let (dpi, straighten) = (opts.dpi, opts.straighten);
                    scope.spawn(move || {
                        let mut engine: Option<Result<crate::ocr::OcrEngine, String>> = None;
                        loop {
                            let job = rx.lock().map_err(|_| ()).and_then(|r| r.recv().map_err(|_| ()));
                            let Ok(job) = job else { break };
                            let e = engine.get_or_insert_with(|| crate::ocr::OcrEngine::new(settings.clone()).map_err(|e| e.to_string()));
                            let done = match e {
                                Ok(e) => (job.index, page_words(e, job.img, dpi, straighten, job.size).map_err(|e| e.to_string()), false),
                                Err(msg) => (job.index, Err(msg.clone()), true),
                            };
                            if tx.send(done).is_err() {
                                break;
                            }
                        }
                    });
                }
                spawned = true;
            }
            if job_tx.send(Job { index, img, size: (tf.width(), tf.height()) }).is_err() {
                break;
            }
            sent += 1;
            while let Ok(d) = done_rx.try_recv() {
                collect(d, &mut results, &mut report, &mut failure);
                finished += 1;
                progress(finished, scanned.len());
            }
        }
        drop(job_tx);
        drop(done_tx);
        while finished < sent {
            let Ok(d) = done_rx.recv() else { break };
            collect(d, &mut results, &mut report, &mut failure);
            finished += 1;
            progress(finished, scanned.len());
        }
        Ok(())
    })?;
    if let Some(e) = failure {
        return Err(anyhow!("OCR is not available: {e}"));
    }
    drop(document);
    results.sort_by_key(|r| r.0);
    let mut edits = Vec::new();
    for (index, words) in results {
        if words.is_empty() {
            report.empty.push(index + 1);
            continue;
        }
        report.pages.push(index + 1);
        report.words += words.len();
        edits.push(TextEdit::HiddenText { page: index, words });
    }
    if edits.is_empty() {
        report.notes.push("No text was found on the scanned pages.".into());
        std::fs::copy(input, output)?;
        return Ok(report);
    }
    let edit = apply_edits(input, password, &edits, output, pdfium_path)?;
    report.notes.extend(edit.notes);
    Ok(report)
}

/// A line of a scan: where it is on the page as it is (not as straightened
/// for OCR).
#[derive(Clone, Debug, PartialEq)]
pub struct ScanBox {
    /// Where its baseline starts, fractions of the displayed page.
    pub x: f32,
    pub y: f32,
    /// Its length along the baseline, and how far its letters reach above and
    /// below the baseline, in points.
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    /// The baseline's direction in degrees, counter-clockwise.
    pub angle: f32,
    /// Its words as recognised, and where each starts and ends along the
    /// baseline (points from the line's start): an edit rewrites only the
    /// words that change.
    pub words: Vec<ScanWord>,
    /// Free space after its end (points): words after a longer
    /// replacement can move into it.
    pub room: f32,
}

/// A word of a [`ScanBox`].
#[derive(Clone, Debug, PartialEq)]
pub struct ScanWord {
    pub text: String,
    pub start: f32,
    pub end: f32,
    /// Its letters' style, which words written in its place take.
    pub bold: bool,
    pub italic: bool,
    /// Its colour when it is not the line's (a word in red).
    pub color: Option<[u8; 3]>,
}

impl ScanBox {
    /// The part of the line from `start` to `end` points along it (`pw`,
    /// `ph`: the displayed page's size).
    pub(crate) fn part(&self, start: f32, end: f32, pw: f32, ph: f32) -> ScanBox {
        let th = (self.angle as f64).to_radians();
        // Along the baseline: right and up the displayed page (y down).
        let (dx, dy) = ((start as f64 * th.cos()) as f32, (-(start as f64) * th.sin()) as f32);
        ScanBox { x: self.x + dx / pw, y: self.y + dy / ph, width: (end - start).max(0.0), words: Vec::new(), ..self.clone() }
    }

    /// The corners (displayed page, points) of the box grown by `pad` points
    /// along the line and `vpad` across it: top left, top right, bottom
    /// right, bottom left.
    pub(crate) fn corners(&self, pw: f64, ph: f64, pad: f64, vpad: f64) -> [(f64, f64); 4] {
        let th = (self.angle as f64).to_radians();
        let (u, up) = ((th.cos(), -th.sin()), (-th.sin(), -th.cos()));
        let o = (self.x as f64 * pw, self.y as f64 * ph);
        let at = |along: f64, above: f64| (o.0 + along * u.0 + above * up.0, o.1 + along * u.1 + above * up.1);
        let (w, a, d) = (self.width as f64, self.ascent as f64, self.descent as f64);
        [at(-pad, a + vpad), at(w + pad, a + vpad), at(w + pad, -d - vpad), at(-pad, -d - vpad)]
    }
}

/// A line of recognised words, in the straightened image (points).
pub(crate) struct OcrLine<'a> {
    /// Its words from left to right.
    pub words: Vec<&'a crate::ocr::OcrWord>,
    pub baseline: f32,
    pub size: f32,
    pub top: f32,
    pub bottom: f32,
    pub x0: f32,
    pub x1: f32,
}

impl OcrLine<'_> {
    /// Its words with a space between them; a bullet read as a letter is
    /// put right.
    pub fn texts(&self) -> Vec<String> {
        let mut out: Vec<String> = self.words.iter().map(|w| w.text.trim().to_string()).collect();
        if self.words.len() > 1 && crate::ocr::misread_bullet(self.words[0], self.words[1], self.size) {
            out[0] = "•".into();
        }
        out
    }
}

/// The lines of recognised words: Tesseract's, joined when it split one line
/// in two (the halves of a line with a wide gap). Words of a line share its
/// baseline and size, so readers take them as one line. Specks are left out.
pub(crate) fn ocr_lines(words: &[crate::ocr::OcrWord]) -> Vec<OcrLine<'_>> {
    let baseline_of = |w: &crate::ocr::OcrWord| {
        let h = w.bbox.height();
        w.baseline.filter(|b| *b > w.bbox.y0 && *b <= w.bbox.y1 + 0.3 * h).unwrap_or(w.bbox.y1 - 0.2 * h)
    };
    let words: Vec<&crate::ocr::OcrWord> = words
        .iter()
        .filter(|w| {
            let text = w.text.trim();
            // Marks without a letter or digit and with little confidence are specks.
            !text.is_empty() && w.bbox.width() > 0.0 && w.bbox.height() > 0.0 && (w.confidence >= 30.0 || text.chars().any(char::is_alphanumeric))
        })
        .collect();
    let median = |mut v: Vec<f32>| {
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    let mut by_key: std::collections::BTreeMap<(u32, u32, u32), Vec<&crate::ocr::OcrWord>> = std::collections::BTreeMap::new();
    for w in &words {
        by_key.entry(w.line_key).or_default().push(w);
    }
    let mut lines: Vec<OcrLine> = by_key
        .into_values()
        .map(|ws| {
            let baseline = median(ws.iter().map(|w| baseline_of(w)).collect());
            let top = ws.iter().map(|w| w.bbox.y0).fold(f32::MAX, f32::min);
            let bottom = ws.iter().map(|w| w.bbox.y1).fold(f32::MIN, f32::max);
            // Capitals and ascenders reach about 0.72 em above the baseline.
            let h = median(ws.iter().map(|w| w.bbox.height()).collect());
            let size = ((baseline - top) / 0.72).clamp(h * 0.5, h * 1.6).max(1.0);
            let x0 = ws.iter().map(|w| w.bbox.x0).fold(f32::MAX, f32::min);
            let x1 = ws.iter().map(|w| w.bbox.x1).fold(f32::MIN, f32::max);
            OcrLine { words: ws, baseline, size, top, bottom, x0, x1 }
        })
        .collect();
    lines.sort_by(|a, b| a.baseline.total_cmp(&b.baseline).then(a.x0.total_cmp(&b.x0)));
    let mut k = 0;
    while k < lines.len() {
        let mut j = k + 1;
        while j < lines.len() && lines[j].baseline - lines[k].baseline < 0.3 * lines[k].size.min(lines[j].size) {
            let (a, b) = (&lines[k], &lines[j]);
            let gap = if b.x0 >= a.x1 { b.x0 - a.x1 } else if a.x0 >= b.x1 { a.x0 - b.x1 } else { -1.0 };
            if gap >= 0.0 && gap < 2.5 * a.size.max(b.size) && (a.size - b.size).abs() < 0.25 * a.size.max(b.size) {
                let b = lines.remove(j);
                let a = &mut lines[k];
                let (na, nb) = (a.words.len() as f32, b.words.len() as f32);
                a.baseline = (a.baseline * na + b.baseline * nb) / (na + nb);
                a.size = (a.size * na + b.size * nb) / (na + nb);
                a.top = a.top.min(b.top);
                a.bottom = a.bottom.max(b.bottom);
                a.x0 = a.x0.min(b.x0);
                a.x1 = a.x1.max(b.x1);
                a.words.extend(b.words);
                continue;
            }
            j += 1;
        }
        k += 1;
    }
    for l in &mut lines {
        l.words.sort_by(|a, b| a.bbox.x0.total_cmp(&b.bbox.x0));
    }
    lines
}

/// The angle (degrees counter-clockwise) and length of the segment from
/// `a` to `b` (displayed page, y down).
fn direction(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let mut angle = (-dy).atan2(dx).to_degrees();
    if angle.abs() < 0.01 {
        angle = 0.0;
    }
    (angle, (dx * dx + dy * dy).sqrt())
}

/// The words of a rendered page (`page`: its size in points) where they
/// are on the page as it is, not as straightened for OCR.
pub(crate) fn page_words(engine: &mut crate::ocr::OcrEngine, img: image::DynamicImage, dpi: f32, straighten: bool, page: (f32, f32)) -> anyhow::Result<Vec<HiddenWord>> {
    // The image's size in points (rounded to whole pixels, so a little off
    // the page's).
    let (iw, ih) = (img.width() as f32 * 72.0 / dpi, img.height() as f32 * 72.0 / dpi);
    let scale = page.0 / iw.max(1.0);
    let (_, words, scan) = crate::ocr::recognize_upright(engine, img, dpi, straighten)?;
    let mut out = Vec::new();
    for line in ocr_lines(&words) {
        let n = line.words.len();
        for (k, (w, mut text)) in line.words.iter().zip(line.texts()).enumerate() {
            let a = scan.to_original(w.bbox.x0, line.baseline, iw, ih);
            let b = scan.to_original(w.bbox.x1, line.baseline, iw, ih);
            let (angle, width) = direction(a, b);
            // A space after each word but the line's last, so the words
            // come out apart when the text is copied.
            if k + 1 < n {
                text.push(' ');
            }
            out.push(HiddenWord { text, x: a.0 / iw, y: a.1 / ih, width: width * scale, size: line.size * scale, angle });
        }
    }
    Ok(out)
}

/// The text of a scanned page (0-based), recognised with OCR (`language`:
/// Tesseract languages such as "eng+deu", or "auto"): a line per item, with
/// the style of its letters (size, bold, italic, colour, serif or sans) and
/// its exact box in [`TextItem::scan`]. Edit them with
/// [`super::TextEdit::ScanText`].
pub fn scanned_text(input: &Path, password: Option<&str>, page: usize, language: &str, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<TextItem>> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let p = document.pages().get(page as PdfPageIndex)?;
    let tf = crate::extract::PageTransform::for_text(&p);
    let dpi = 300.0;
    let img = crate::extract::render_page(&p, dpi)?;
    let language = match language.trim() {
        "" | "auto" => {
            let copts = crate::ConvertOptions { ocr_dpi: dpi, ..Default::default() };
            crate::choose_language(&document, &[page], &img, &copts, &mut |_| {})
        }
        l => l.to_string(),
    };
    let settings = crate::ocr::OcrSettings { language, ..Default::default() };
    drop(p);
    drop(document);
    let (iw, ih) = (img.width() as f32 * 72.0 / dpi, img.height() as f32 * 72.0 / dpi);
    let scale = tf.width() / iw.max(1.0);
    let mut engine = crate::ocr::OcrEngine::new(settings.clone())?;
    let (img, words, scan) = crate::ocr::recognize_upright(&mut engine, img, dpi, true)?;
    // The style of the letters, as conversion finds it.
    let mut raw = crate::model::RawPage { width: img.width() as f32 * 72.0 / dpi, height: img.height() as f32 * 72.0 / dpi, ..Default::default() };
    crate::ocr::words_to_glyphs(&mut raw, &words, &img, &settings);
    let rgb = img.to_rgb8();
    let gray = img.to_luma8();
    let mut items = Vec::new();
    // Per style of letters (class, bold, italic): the ink boxes of its
    // letters, to name the installed font that looks like them.
    type Key = (crate::model::Generic, bool, bool);
    let mut letters: std::collections::HashMap<Key, Vec<(char, f64, f64)>> = std::collections::HashMap::new();
    let mut keys = Vec::new();
    let mut line_letters = Vec::new();
    for line in ocr_lines(&words) {
        let text = line.texts().join(" ");
        let r = crate::model::Rect::new(line.x0, line.top, line.x1, line.bottom);
        let glyphs: Vec<&crate::model::Glyph> = raw.glyphs.iter().filter(|g| r.expand(1.0).contains_point(g.bbox.cx(), g.bbox.cy())).collect();
        // The style most of its letters have.
        let mut counts: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        for g in &glyphs {
            *counts.entry(g.style).or_default() += 1;
        }
        let style = counts.into_iter().max_by_key(|(s, n)| (*n, usize::MAX - s)).and_then(|(s, _)| raw.styles.get(s)).cloned().unwrap_or_default();
        let a = scan.to_original(line.x0, line.baseline, iw, ih);
        let b = scan.to_original(line.x1, line.baseline, iw, ih);
        let (angle, width) = direction(a, b);
        let texts = line.texts();
        // Each word's own style: most of its letters'.
        let word_style = |w: &crate::ocr::OcrWord| {
            let mut counts: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
            for g in glyphs.iter().filter(|g| w.bbox.expand(0.5).contains_point(g.bbox.cx(), g.bbox.cy())) {
                *counts.entry(g.style).or_default() += 1;
            }
            counts.into_iter().max_by_key(|(s, n)| (*n, usize::MAX - s)).and_then(|(s, _)| raw.styles.get(s)).cloned().unwrap_or_else(|| style.clone())
        };
        let differs = |a: &crate::model::Rgb, b: &crate::model::Rgb| (a.0 as i32 - b.0 as i32).abs() + (a.1 as i32 - b.1 as i32).abs() + (a.2 as i32 - b.2 as i32).abs() > 90;
        let words = line
            .words
            .iter()
            .zip(texts)
            .map(|(w, text)| {
                let ws = word_style(w);
                let color = differs(&ws.color, &style.color).then_some([ws.color.0, ws.color.1, ws.color.2]);
                ScanWord { text, start: (w.bbox.x0 - line.x0) * scale, end: (w.bbox.x1 - line.x0) * scale, bold: ws.bold, italic: ws.italic, color }
            })
            .collect();
        let at = ScanBox { x: a.0 / iw, y: a.1 / ih, width: width * scale, ascent: (line.baseline - line.top) * scale, descent: (line.bottom - line.baseline) * scale, angle, words, room: 0.0 };
        // The box on the page, square to it.
        let corners = [(line.x0, line.top), (line.x1, line.top), (line.x1, line.bottom), (line.x0, line.bottom)].map(|(x, y)| scan.to_original(x, y, iw, ih));
        let (x0, x1) = (corners.iter().map(|c| c.0).fold(f32::MAX, f32::min), corners.iter().map(|c| c.0).fold(f32::MIN, f32::max));
        let (y0, y1) = (corners.iter().map(|c| c.1).fold(f32::MAX, f32::min), corners.iter().map(|c| c.1).fold(f32::MIN, f32::max));
        let family = match style.generic {
            crate::model::Generic::Serif => "serif",
            crate::model::Generic::Mono => "monospace",
            _ => "sans-serif",
        };
        let key: Key = (style.generic, style.bold, style.italic);
        // In the line's own size, so lines of other sizes compare.
        let em = if style.size > 0.0 { style.size } else { line.size } as f64;
        let mine: Vec<(char, f64, f64)> = line.words.iter().flat_map(|w| letter_inks(&gray, dpi, w)).map(|(c, wd, ht)| (c, wd / em, ht / em)).collect();
        letters.entry(key).or_default().extend(mine.iter().copied());
        line_letters.push(mine);
        keys.push(key);
        let size = if style.size > 0.0 { style.size * scale } else { line.size * scale };
        // Black letters are as dark as the scan has them (scans blur and
        // lighten them), so new words match the old.
        let mut color = [style.color.0, style.color.1, style.color.2];
        if color.iter().all(|c| *c < 80) {
            if let Some(tone) = ink_tone(&rgb, dpi, &r) {
                color = tone;
            }
        }
        items.push(TextItem {
            objects: Vec::new(),
            rtl: super::objects::first_strong_rtl(&text),
            text,
            x: x0 / iw,
            y: y0 / ih,
            w: (x1 - x0) / iw,
            h: (y1 - y0) / ih,
            font: family.to_string(),
            size,
            bold: style.bold,
            italic: style.italic,
            color,
            invisible: false,
            vertical: false,
            paragraph: usize::MAX,
            baseline: at.y,
            outlined: true,
            scan: Some(at),
        });
    }
    // The free space after each line: up to the edge of its column (the
    // furthest end of the lines over and under it) and short of a line
    // beside it.
    let page_w = tf.width();
    let boxes: Vec<(f32, f32, f32, f32, f32)> = items.iter().map(|i| (i.x, i.y, i.x + i.w, i.y + i.h, i.size)).collect();
    for (k, item) in items.iter_mut().enumerate() {
        let (x0, y0, x1, y1, size) = boxes[k];
        let Some(at) = item.scan.as_mut() else { continue };
        if at.angle.abs() > 2.0 {
            continue;
        }
        let edge = boxes.iter().filter(|b| b.0 < x1 && b.2 > x0).map(|b| b.2).fold(x1, f32::max);
        let beside = boxes
            .iter()
            .enumerate()
            .filter(|(j, b)| *j != k && b.0 >= x1 - 0.002 && b.3.min(y1) - b.1.max(y0) > 0.3 * (b.3 - b.1).min(y1 - y0))
            .map(|(_, b)| b.0 - size / page_w)
            .fold(f32::MAX, f32::min);
        at.room = ((edge.min(beside) - x1) * page_w).max(0.0);
    }
    // The installed family closest to the letters of each line, judged
    // with the lines next to it in the same style (one line has few
    // letters); lines with too few take their style's on the page. With
    // none installed, or too few letters, the class names the font.
    let class = |key: &Key| {
        let serif = match key.0 {
            crate::model::Generic::Serif => Some(true),
            crate::model::Generic::Sans => Some(false),
            _ => None,
        };
        (serif, key.0 == crate::model::Generic::Mono)
    };
    type Faces = std::collections::HashMap<(String, bool), f64>;
    let rank = |found: &[(char, f64, f64)], key: &Key| -> Option<Faces> {
        let (serif, mono) = class(key);
        let sig = super::fontmatch::sig_of_ink(found, serif, mono, key.2)?;
        let r: Faces = super::fontmatch::ranked_faces(&sig, key.1, key.2).into_iter().map(|(f, b, d)| ((f, b), d)).collect();
        (!r.is_empty()).then_some(r)
    };
    let best = |r: &Faces| r.iter().min_by(|a, b| a.1.total_cmp(b.1).then_with(|| a.0.cmp(b.0))).map(|(f, _)| f.clone());
    let by_style: std::collections::HashMap<Key, (String, bool)> = letters.iter().filter_map(|(key, found)| rank(found, key).and_then(|r| best(&r)).map(|f| (*key, f))).collect();
    let by_line: Vec<Option<Faces>> = line_letters.iter().zip(&keys).map(|(found, key)| rank(found, key)).collect();
    for i in 0..items.len() {
        let mut total = Faces::new();
        for j in i.saturating_sub(2)..(i + 3).min(items.len()) {
            // The same style, with no other style between.
            if (j.min(i)..=j.max(i)).any(|k| keys[k] != keys[i]) {
                continue;
            }
            let Some(r) = &by_line[j] else { continue };
            let weight = if j == i { 1.0 } else { 0.5 };
            for (f, d) in r {
                *total.entry(f.clone()).or_default() += weight * d;
            }
        }
        if let Some((family, bold)) = best(&total).or_else(|| by_style.get(&keys[i]).cloned()) {
            items[i].font = super::fontmatch::family_name(&family);
            // The face that fits says whether the letters are bold (a page
            // all in bold has no lighter letters to tell by); words that
            // differ from the line still do.
            if items[i].bold != bold {
                if let Some(at) = items[i].scan.as_mut() {
                    for w in &mut at.words {
                        w.bold = !w.bold;
                    }
                }
            }
            items[i].bold = bold;
        }
    }
    Ok(items)
}

/// The ink boxes (pixels: letter, width, height) of the letters of a
/// recognised word, measured in the scan: the word's dark blobs, those one
/// above the other joined (the dot of an i), paired with its letters when
/// there are as many. Touching or broken letters give none.
fn letter_inks(gray: &image::GrayImage, dpi: f32, w: &crate::ocr::OcrWord) -> Vec<(char, f64, f64)> {
    let k = dpi / 72.0;
    let chars: Vec<char> = w.text.trim().chars().collect();
    if chars.len() < 2 || !chars.iter().all(|c| c.is_alphanumeric()) {
        return Vec::new();
    }
    let (x0, y0) = ((w.bbox.x0 * k).floor().max(0.0) as u32, (w.bbox.y0 * k).floor().max(0.0) as u32);
    let (x1, y1) = (((w.bbox.x1 * k).ceil() as u32 + 1).min(gray.width()), ((w.bbox.y1 * k).ceil() as u32 + 1).min(gray.height()));
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return Vec::new();
    }
    let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut lums: Vec<u8> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| gray.get_pixel(x, y).0[0])).collect();
    let ink_at: Vec<bool> = {
        let all = lums.clone();
        lums.sort_unstable();
        let (ink, paper) = (lums[lums.len() / 50] as u32, lums[lums.len() * 3 / 4] as u32);
        if paper < ink + 60 {
            return Vec::new();
        }
        let limit = (ink + paper) / 2;
        all.iter().map(|&l| (l as u32) < limit).collect()
    };
    // Blobs: 8-connected ink, by flood fill.
    let mut label = vec![usize::MAX; bw * bh];
    let mut blobs: Vec<[usize; 4]> = Vec::new();
    for start in 0..bw * bh {
        if !ink_at[start] || label[start] != usize::MAX {
            continue;
        }
        let id = blobs.len();
        let mut b = [usize::MAX, usize::MAX, 0, 0];
        let mut stack = vec![start];
        label[start] = id;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % bw, i / bw);
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= bw as i64 || ny >= bh as i64 {
                        continue;
                    }
                    let j = ny as usize * bw + nx as usize;
                    if ink_at[j] && label[j] == usize::MAX {
                        label[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        blobs.push(b);
    }
    // Specks out; blobs over each other (most of the narrower one's width)
    // are one letter.
    blobs.retain(|b| (b[2] - b[0] + 1) * (b[3] - b[1] + 1) > 2);
    blobs.sort_by_key(|b| b[0]);
    let mut merged: Vec<[usize; 4]> = Vec::new();
    for b in blobs {
        if let Some(m) = merged.last_mut() {
            let overlap = (m[2].min(b[2]) as i64 - m[0].max(b[0]) as i64 + 1).max(0) as usize;
            let narrow = (m[2] - m[0] + 1).min(b[2] - b[0] + 1);
            if overlap * 10 >= narrow * 7 {
                *m = [m[0].min(b[0]), m[1].min(b[1]), m[2].max(b[2]), m[3].max(b[3])];
                continue;
            }
        }
        merged.push(b);
    }
    if merged.len() != chars.len() {
        return Vec::new();
    }
    // The pairs make sense when tall letters (capitals, digits, ascenders)
    // are tall and small letters are not, else letters touch or break.
    let height = |b: &[usize; 4]| (b[3] - b[1] + 1) as f64;
    let tall = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || "bdhkl".contains(c);
    let small = |c: char| "acemnorsuvwxz".contains(c);
    let top = chars.iter().zip(&merged).filter(|(c, _)| tall(**c)).map(|(_, b)| height(b)).fold(0.0, f64::max);
    let shorts: Vec<f64> = chars.iter().zip(&merged).filter(|(c, _)| small(**c)).map(|(_, b)| height(b)).collect();
    let ok = chars.iter().zip(&merged).all(|(c, b)| (!tall(*c) || height(b) >= 0.85 * top) && (!small(*c) || top == 0.0 || height(b) <= 0.85 * top))
        && shorts.iter().all(|h| shorts.iter().all(|g| (h - g).abs() <= 0.2 * h.max(*g)));
    if !ok {
        return Vec::new();
    }
    let pt = 72.0 / dpi as f64;
    chars.into_iter().zip(merged).map(|(c, b)| (c, (b[2] - b[0] + 1) as f64 * pt, (b[3] - b[1] + 1) as f64 * pt)).collect()
}

/// How dark the ink in `r` (points) of a scan rendered at `dpi` looks, when
/// it is dark.
fn ink_tone(rgb: &image::RgbImage, dpi: f32, r: &crate::model::Rect) -> Option<[u8; 3]> {
    let k = dpi / 72.0;
    let (x0, y0) = ((r.x0 * k).max(0.0) as u32, (r.y0 * k).max(0.0) as u32);
    let (x1, y1) = (((r.x1 * k) as u32).min(rgb.width()), ((r.y1 * k) as u32).min(rgb.height()));
    let lum = |p: &image::Rgb<u8>| (p.0[0] as u32 * 299 + p.0[1] as u32 * 587 + p.0[2] as u32 * 114) / 1000;
    let mut px: Vec<(u32, [u8; 3])> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| rgb.get_pixel(x, y)).map(|p| (lum(p), p.0)).collect();
    if px.len() < 20 {
        return None;
    }
    px.sort_by_key(|p| p.0);
    let (ink, paper) = (px[px.len() / 50].0, px[px.len() * 3 / 4].0);
    if paper < ink + 60 {
        return None;
    }
    // The ink without its soft edges (pixels in the darkest quarter between
    // the darkest and the paper), on average: about how dark the letters
    // look.
    let dark: Vec<[u8; 3]> = px.iter().filter(|p| p.0 < ink + (paper - ink) / 4).map(|p| p.1).collect();
    let tone = [0, 1, 2].map(|c| (dark.iter().map(|p| p[c] as u32).sum::<u32>() / dark.len() as u32) as u8);
    (lum(&image::Rgb(tone)) < 140).then_some(tone)
}

/// Find and replace on the scanned pages of a PDF (`pages`, 0-based; all its
/// scanned pages when empty): their lines are recognised ([`scanned_text`])
/// and each line with a match becomes a [`TextEdit::ScanText`], which
/// rewrites the changed words in the picture. The `replacements` (find,
/// replace with) apply one after the other to each line's text, so a line
/// is read and rewritten once for all of them. Returns the edits, the
/// number of matches of each replacement and the scanned pages looked at.
/// Other pages are left to [`super::find_text`].
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn scan_replace(input: &Path, password: Option<&str>, replacements: &[(&str, &str)], opts: super::FindOptions, pages: &[usize], language: &str, pdfium_path: Option<&Path>) -> anyhow::Result<(Vec<super::TextEdit>, Vec<usize>, Vec<usize>)> {
    let finders = replacements.iter().map(|(q, r)| Ok((super::search::Finder::new(q, opts)?, *r))).collect::<anyhow::Result<Vec<_>>>()?;
    // Pages with a picture over half of them, a quick first look; the
    // editable text then tells which are scans.
    let pictured: Vec<usize> = {
        let pdfium = crate::load_pdfium(pdfium_path)?;
        let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
        let count = document.pages().len() as usize;
        let wanted: Vec<usize> = if pages.is_empty() { (0..count).collect() } else { pages.iter().copied().filter(|p| *p < count).collect() };
        wanted
            .into_iter()
            .filter(|&i| {
                let Ok(p) = document.pages().get(i as PdfPageIndex) else { return false };
                let area = (p.width().value * p.height().value).max(1.0);
                p.objects().iter().any(|o| matches!(o, PdfPageObject::Image(_)) && o.bounds().is_ok_and(|b| b.width().value * b.height().value > 0.5 * area))
            })
            .collect()
    };
    let (mut edits, mut found, mut scanned) = (Vec::new(), vec![0; replacements.len()], Vec::new());
    for page in pictured {
        if !super::page_text(input, password, page, pdfium_path)?.scanned {
            continue;
        }
        scanned.push(page);
        for line in scanned_text(input, password, page, language, pdfium_path)? {
            let Some(at) = line.scan.clone() else { continue };
            let mut text = line.text.clone();
            for (k, (finder, replacement)) in finders.iter().enumerate() {
                let hits = finder.find(&text);
                if hits.is_empty() {
                    continue;
                }
                found[k] += hits.len();
                let chars: Vec<char> = text.chars().collect();
                let (mut out, mut last) = (String::new(), 0);
                for (s, e, groups) in &hits {
                    out.extend(&chars[last..*s]);
                    out.push_str(&super::search::expand(replacement, groups));
                    last = *e;
                }
                out.extend(&chars[last..]);
                text = out;
            }
            if text == line.text {
                continue;
            }
            // The installed family named for the scan (or its class).
            let family = line.font.as_str();
            let style = super::NewTextStyle { family: family.into(), bold: line.bold, italic: line.italic, ..Default::default() };
            edits.push(super::TextEdit::ScanText { page, at, text, size: line.size, color: line.color, style, fit: true });
        }
    }
    Ok((edits, found, scanned))
}

/// The edits replacing found text on a scanned page: `wanted` holds, in
/// reading order, each found text and its replacement. Each is looked for
/// in the recognised lines from where the one before it was, and the lines
/// with any become [`TextEdit::ScanText`] edits.
pub(crate) fn scan_match_edits(input: &Path, password: Option<&str>, page: usize, wanted: &[(String, String)], pdfium_path: Option<&Path>) -> anyhow::Result<Vec<super::TextEdit>> {
    let lines = scanned_text(input, password, page, "auto", pdfium_path)?;
    // Per line: the pieces replaced (char start, end, new text).
    let mut changes: Vec<Vec<(usize, usize, String)>> = vec![Vec::new(); lines.len()];
    let (mut line, mut from) = (0, 0);
    // Case and runs of spaces do not count; one char for one char.
    let fold = |s: &str| -> Vec<char> { s.chars().map(|c| if c.is_whitespace() { ' ' } else { c.to_lowercase().next().unwrap_or(c) }).collect() };
    let folded: Vec<Vec<char>> = lines.iter().map(|l| fold(&l.text)).collect();
    for (found, new) in wanted {
        let needle = fold(&found.split_whitespace().collect::<Vec<_>>().join(" "));
        if needle.is_empty() {
            continue;
        }
        // From where the last match was, then from the top.
        for l in (line..lines.len()).chain(0..line.min(lines.len())) {
            let hay = &folded[l];
            let start = if l == line { from } else { 0 };
            let hit = (start..(hay.len() + 1).saturating_sub(needle.len())).find(|&s| hay[s..s + needle.len()] == needle[..] && !changes[l].iter().any(|c| s < c.1 && s + needle.len() > c.0));
            if let Some(s) = hit {
                changes[l].push((s, s + needle.len(), new.clone()));
                (line, from) = (l, s + needle.len());
                break;
            }
        }
    }
    let mut edits = Vec::new();
    for (item, mut ch) in lines.into_iter().zip(changes) {
        let Some(at) = item.scan.clone() else { continue };
        if ch.is_empty() {
            continue;
        }
        ch.sort_by_key(|c| c.0);
        let chars: Vec<char> = item.text.chars().collect();
        let (mut text, mut last) = (String::new(), 0);
        for (s, e, new) in ch {
            text.extend(&chars[last..s]);
            text.push_str(&new);
            last = e;
        }
        text.extend(&chars[last..]);
        // The installed family named for the scan (or its class).
            let family = item.font.as_str();
        let style = super::NewTextStyle { family: family.into(), bold: item.bold, italic: item.italic, ..Default::default() };
        edits.push(super::TextEdit::ScanText { page, at, text, size: item.size, color: item.color, style, fit: true });
    }
    Ok(edits)
}
