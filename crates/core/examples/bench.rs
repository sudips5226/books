//! Times what the app and the command line do with a large PDF: converting
//! it, and what opening a page for editing, editing it and searching cost.
//!
//! `cargo run --release -p pdf2word-core --example bench -- FILE.pdf [--repeat N] [--convert flow,continuous,exact,md|none] [--json]`
//!
//! `--repeat N` first joins N copies of FILE into one long PDF (a
//! 117-page book becomes 1,170 pages with 10), to see how the times grow
//! with the length of the document. `--convert` chooses the conversions
//! timed (all four by default). `--json` prints one JSON object (step →
//! seconds, step → memory it needed, and the peak memory) for
//! `tools/bench.py`.
//!
//! A step's memory is the most it allocated at once beyond what was held
//! when it started, counted by this program's allocator: what the Rust code
//! (lopdf's objects, layouts, the DOCX) holds, not PDFium's own memory. It
//! does not depend on the machine. The peak memory is the whole process's
//! (Linux only).

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use pdf2word_core::edit::{self, FindOptions, StyleFilter, TextEdit};
use pdf2word_core::{ConvertOptions, LayoutMode, OcrMode, Progress};

/// The system allocator, counting what is held.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn held(more: usize) {
    let now = LIVE.fetch_add(more, Ordering::Relaxed) + more;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = System.alloc(layout);
        if !p.is_null() {
            held(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = System.alloc_zeroed(layout);
        if !p.is_null() {
            held(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = System.realloc(ptr, layout, new_size);
        if !p.is_null() {
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            held(new_size);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Starts measuring a step's memory: returns what is held now.
fn step_start() -> usize {
    let now = LIVE.load(Ordering::Relaxed);
    PEAK.store(now, Ordering::Relaxed);
    now
}

struct Timings {
    steps: Vec<(String, f64)>,
    memory: Vec<(String, f64)>,
    json: bool,
}

impl Timings {
    fn record(&mut self, name: &str, seconds: f64) {
        if !self.json {
            eprintln!("{name:<36} {seconds:>9.3} s");
        }
        self.steps.push((name.to_string(), seconds));
    }

    /// Records the memory step `name` needed, from `before` (see [`step_start`]).
    fn record_memory(&mut self, name: &str, before: usize) {
        let mb = PEAK.load(Ordering::Relaxed).saturating_sub(before) as f64 / (1 << 20) as f64;
        if !self.json {
            eprintln!("{:<36} {mb:>9.0} MB allocated", "");
        }
        self.memory.push((name.to_string(), mb));
    }

    /// Runs `f` (the fastest of `runs` runs counts, so that a busy machine
    /// disturbs the figures less) and records its time.
    fn time<T>(&mut self, name: &str, runs: usize, mut f: impl FnMut() -> anyhow::Result<T>) -> anyhow::Result<T> {
        let mut best = f64::MAX;
        let mut out = None;
        let before = step_start();
        for _ in 0..runs.max(1) {
            let start = Instant::now();
            let r = f()?;
            best = best.min(start.elapsed().as_secs_f64());
            out = Some(r);
        }
        self.record(name, best);
        self.record_memory(name, before);
        Ok(out.unwrap())
    }
}

/// The most memory the process has held, in megabytes (Linux only).
fn peak_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: f64 = status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb / 1024.0)
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut file = None;
    let mut repeat = 1usize;
    let mut json = false;
    let mut conversions = "flow,continuous,exact,md".to_string();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--repeat" => repeat = it.next().and_then(|n| n.parse().ok()).unwrap_or(1),
            "--json" => json = true,
            "--convert" => conversions = it.next().cloned().unwrap_or_default(),
            _ => file = Some(PathBuf::from(a)),
        }
    }
    let file = file.ok_or_else(|| anyhow::anyhow!("usage: bench FILE.pdf [--repeat N] [--convert flow,continuous,exact,md|none] [--json]"))?;
    let dir = std::env::temp_dir().join(format!("pdf2word-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let mut t = Timings { steps: Vec::new(), memory: Vec::new(), json };

    let input = if repeat > 1 {
        let long = dir.join("long.pdf");
        let copies: Vec<(PathBuf, Option<String>)> = (0..repeat).map(|_| (file.clone(), None)).collect();
        pdf2word_core::pages::merge(&copies, &long)?;
        long
    } else {
        file.clone()
    };
    let size = std::fs::metadata(&input)?.len();
    let info = t.time("inspect", 3, || pdf2word_core::inspect(&input, None, None))?;
    let pages = info.pages;
    let last = pages - 1;
    // A page in the middle, as a reader would open it.
    let page = pages / 2;
    if !json {
        eprintln!("{} — {pages} pages, {:.1} MB", input.display(), size as f64 / 1e6);
    }

    let png = dir.join("page.png");
    t.time("render a page", 3, || pdf2word_core::render_page_png(&input, None, page, 1200, &png, None))?;
    // What the app does to show a page for editing: the first page read
    // parses the file, the pages turned to after it should not again.
    let open = |p: usize| -> anyhow::Result<edit::PageText> {
        let text = edit::page_text(&input, None, p, None)?;
        edit::annotation_texts(&input, None, Some(p))?;
        edit::page_links(&input, None, p)?;
        edit::page_comments(&input, None, Some(p))?;
        edit::document_status(&input, None)?;
        Ok(text)
    };
    let text = t.time("open a page for editing", 1, || open(page))?;
    let mut next = page;
    t.time("turn to the next page", 3, || {
        next = (next + 1) % pages;
        open(next)
    })?;

    // One word changed in the middle of the document, then on the last page.
    let item = text.items.iter().find(|i| i.text.chars().filter(|c| c.is_alphabetic()).count() > 3);
    if let Some(item) = item {
        let edited = dir.join("edited.pdf");
        let edit = [TextEdit::Replace { page, objects: item.objects.clone(), text: item.text.to_uppercase(), fit: false }];
        t.time("edit a line", 3, || edit::apply_edits(&input, None, &edit, &edited, None))?;
        let last_text = edit::page_text(&input, None, last, None)?;
        if let Some(i) = last_text.items.first() {
            let edit = [TextEdit::Replace { page: last, objects: i.objects.clone(), text: i.text.clone() + ".", fit: false }];
            t.time("edit the last page", 3, || edit::apply_edits(&input, None, &edit, &edited, None))?;
        }
        let compact = dir.join("compact.pdf");
        t.time("compact after an edit", 1, || edit::compact(&edited, None, &compact, None))?;
    }
    // A word on some pages, and one on nearly every page.
    let found = t.time("find a word", 1, || edit::find_text_with(&input, None, "Homöomorphismus", FindOptions::default(), &StyleFilter::default(), None))?;
    t.time("find a common word", 1, || edit::find_text_with(&input, None, "die", FindOptions::default(), &StyleFilter::default(), None))?;
    if !json {
        eprintln!("({} matches of the word)", found.len());
    }

    for kind in conversions.split(',').map(str::trim).filter(|k| !k.is_empty() && *k != "none") {
        let (mode, out) = match kind {
            "flow" => (LayoutMode::Flow, "out.docx"),
            "continuous" => (LayoutMode::Continuous, "out.docx"),
            "exact" => (LayoutMode::Exact, "out.docx"),
            "md" => (LayoutMode::Flow, "out.md"),
            k => anyhow::bail!("unknown conversion {k} (flow, continuous, exact or md)"),
        };
        let opts = ConvertOptions { layout_mode: mode, ocr_mode: OcrMode::Never, ..Default::default() };
        let out = dir.join(out);
        // When the pages have been read and the document is put together.
        let mut read = None;
        let before = step_start();
        let start = Instant::now();
        pdf2word_core::convert(&input, &out, &opts, None, &mut |p| {
            if matches!(p, Progress::Writing) {
                read = Some(start.elapsed().as_secs_f64());
            }
        })?;
        let total = start.elapsed().as_secs_f64();
        let name = if kind == "md" { "convert to Markdown".to_string() } else { format!("convert ({kind})") };
        t.record(&name, total);
        t.record_memory(&name, before);
        if let Some(r) = read.filter(|_| kind == "flow") {
            t.record("convert: reading the pages", r);
            t.record("convert: building and writing", total - r);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    let peak = peak_mb();
    if !json {
        if let Some(mb) = peak {
            eprintln!("{:<36} {mb:>9.0} MB", "peak memory");
        }
    }

    if json {
        let steps: Vec<String> = t.steps.iter().map(|(n, s)| format!("{:?}: {:.4}", n, s)).collect();
        let memory: Vec<String> = t.memory.iter().map(|(n, m)| format!("{:?}: {:.0}", n, m)).collect();
        let peak = peak.map(|m| format!("{m:.0}")).unwrap_or_else(|| "null".into());
        println!("{{\"file\": {:?}, \"repeat\": {repeat}, \"pages\": {pages}, \"bytes\": {size}, \"peak_mb\": {peak}, \"steps\": {{{}}}, \"memory_mb\": {{{}}}}}", file_name(&file), steps.join(", "), memory.join(", "));
    }
    Ok(())
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
