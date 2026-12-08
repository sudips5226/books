//! Searchable scans: an invisible OCR text layer over the scan.
//!
//! Pages that are only a picture (no usable text) are rendered and
//! recognised; each word is written as invisible text (render mode 3) over
//! the word in the picture, stretched to its width, so the page can be
//! searched, selected and copied and is read aloud, while it looks exactly as
//! before: the scan is not touched. The words are set in an installed font
//! with their Unicode values, so copied text is right in any script.

use std::path::{Path, PathBuf};

use anyhow::anyhow;
use pdfium_render::prelude::*;

use super::{apply_edits, TextEdit};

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

/// The words of a rendered page (`page`: its size in points) where they
/// are on the page as it is, not as straightened for OCR.
pub(crate) fn page_words(engine: &mut crate::ocr::OcrEngine, img: image::DynamicImage, dpi: f32, straighten: bool, page: (f32, f32)) -> anyhow::Result<Vec<HiddenWord>> {
    // The image's size in points (rounded to whole pixels, so a little off
    // the page's).
    let (iw, ih) = (img.width() as f32 * 72.0 / dpi, img.height() as f32 * 72.0 / dpi);
    let scale = page.0 / iw.max(1.0);
    let (_, words, scan) = crate::ocr::recognize_upright(engine, img, dpi, straighten)?;
    // Lines: Tesseract's, joined when it split one line in two (the halves
    // of a line with a wide gap). Words of a line share its baseline and
    // size, so readers take them as one line.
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
    struct Line {
        words: Vec<usize>,
        baseline: f32,
        size: f32,
        x0: f32,
        x1: f32,
    }
    let median = |mut v: Vec<f32>| {
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    let mut by_key: std::collections::BTreeMap<(u32, u32, u32), Vec<usize>> = std::collections::BTreeMap::new();
    for (i, w) in words.iter().enumerate() {
        by_key.entry(w.line_key).or_default().push(i);
    }
    let mut lines: Vec<Line> = by_key
        .into_values()
        .map(|ws| {
            let baseline = median(ws.iter().map(|&i| baseline_of(words[i])).collect());
            let top = ws.iter().map(|&i| words[i].bbox.y0).fold(f32::MAX, f32::min);
            // Capitals and ascenders reach about 0.72 em above the baseline.
            let h = median(ws.iter().map(|&i| words[i].bbox.height()).collect());
            let size = ((baseline - top) / 0.72).clamp(h * 0.5, h * 1.6).max(1.0);
            let x0 = ws.iter().map(|&i| words[i].bbox.x0).fold(f32::MAX, f32::min);
            let x1 = ws.iter().map(|&i| words[i].bbox.x1).fold(f32::MIN, f32::max);
            Line { words: ws, baseline, size, x0, x1 }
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
                a.x0 = a.x0.min(b.x0);
                a.x1 = a.x1.max(b.x1);
                a.words.extend(b.words);
                continue;
            }
            j += 1;
        }
        k += 1;
    }
    let mut out = Vec::new();
    for line in &mut lines {
        line.words.sort_by(|&a, &b| words[a].bbox.x0.total_cmp(&words[b].bbox.x0));
        for (n, &i) in line.words.iter().enumerate() {
            let w = words[i];
            let a = scan.to_original(w.bbox.x0, line.baseline, iw, ih);
            let b = scan.to_original(w.bbox.x1, line.baseline, iw, ih);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let mut angle = (-dy).atan2(dx).to_degrees();
            if angle.abs() < 0.01 {
                angle = 0.0;
            }
            // A space after each word but the line's last, so the words
            // come out apart when the text is copied.
            let mut text = w.text.trim().to_string();
            if n == 0 && line.words.len() > 1 && crate::ocr::misread_bullet(w, words[line.words[1]], line.size) {
                text = "•".into();
            }
            if n + 1 < line.words.len() {
                text.push(' ');
            }
            out.push(HiddenWord { text, x: a.0 / iw, y: a.1 / ih, width: (dx * dx + dy * dy).sqrt() * scale, size: line.size * scale, angle });
        }
    }
    Ok(out)
}
