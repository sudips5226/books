//! `pdf2word` – command-line PDF to DOCX (and ODT, HTML, Markdown, EPUB, XLSX) converter.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{bail, Context};
use clap::Parser;
use pdf2word_core::export::OutputFormat;
use pdf2word_core::{convert, CancelToken, ConvertOptions, LayoutMode, OcrMode, Progress};

#[derive(Parser, Debug)]
#[command(name = "pdf2word", version, about = "Convert PDF to Word (DOCX) preserving layout and formatting, with OCR for scanned pages; also to ODT, HTML, Markdown, EPUB, or an Excel workbook of the tables")]
struct Args {
    /// Input PDF file(s).
    #[arg(required_unless_present = "watch")]
    inputs: Vec<PathBuf>,

    /// Watch a folder: every PDF put there (or changed) is converted once it
    /// is completely written, into -o FOLDER or next to it, until Ctrl-C.
    #[arg(long, value_name = "FOLDER")]
    watch: Option<PathBuf>,

    /// Seconds between looks at the watched folder.
    #[arg(long, default_value_t = 2.0, value_name = "SECONDS")]
    interval: f32,

    /// With --watch: convert the PDFs waiting in the folder, then stop.
    #[arg(long)]
    once: bool,

    /// Print one JSON object per file on standard output, for scripts
    /// (conversions, --watch, --verify-signatures, --pdfua-check); messages
    /// go to standard error.
    #[arg(long)]
    json: bool,

    /// Output file (single input) or directory (multiple inputs). Its
    /// extension chooses the format unless --format is given.
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// What to write: `docx` (default), `odt`, `html`, `md` (Markdown, pictures
    /// in a folder beside it), `epub`, or `xlsx` (the tables, a sheet each).
    #[arg(short, long)]
    format: Option<OutputFormat>,

    /// Layout strategy: `flow` (editable paragraphs, page by page), `continuous`
    /// (one flowing document: Word columns, paragraphs and tables joined across
    /// pages) or `exact` (positioned frames).
    #[arg(short, long, default_value = "flow")]
    mode: LayoutMode,

    /// OCR: `auto` (scanned pages only), `always` or `never`.
    #[arg(long, default_value = "auto")]
    ocr: OcrMode,

    /// Tesseract language(s), e.g. `eng` or `eng+deu`; `auto` detects the
    /// language from the document among the installed ones.
    #[arg(short, long, default_value = "auto")]
    lang: String,

    /// Directory containing Tesseract `*.traineddata` files.
    #[arg(long)]
    tessdata: Option<PathBuf>,

    /// Rendering resolution for OCR.
    #[arg(long, default_value_t = 300.0)]
    ocr_dpi: f32,

    /// Font family for OCR text; `auto` picks Times New Roman, Arial or
    /// Courier New from the letter shapes.
    #[arg(long, default_value = "auto")]
    ocr_font: String,

    /// Pages to convert, 1-based (e.g. `1-3,7,10-`).
    #[arg(short, long)]
    pages: Option<String>,

    /// Password for encrypted PDFs.
    #[arg(long)]
    password: Option<String>,

    /// Do not extract images.
    #[arg(long)]
    no_images: bool,

    /// Do not rasterise vector figures (charts, diagrams).
    #[arg(long)]
    no_figures: bool,

    /// Do not detect tables.
    #[arg(long)]
    no_tables: bool,

    /// Do not assign heading styles.
    #[arg(long)]
    no_headings: bool,

    /// Do not adjust character spacing to keep the PDF's text widths.
    #[arg(long)]
    no_width_compensation: bool,

    /// Do not embed the PDF's fonts into the DOCX.
    #[arg(long)]
    no_embed_fonts: bool,

    /// Keep repeated page tops/bottoms in the body instead of Word headers/footers.
    #[arg(long)]
    no_headers_footers: bool,

    /// Keep list markers as typed text instead of Word numbering.
    #[arg(long)]
    no_lists: bool,

    /// Keep notes at the bottom of the page instead of Word footnotes.
    #[arg(long)]
    no_footnotes: bool,

    /// Do not build paragraph styles (every run carries its full formatting).
    #[arg(long)]
    no_styles: bool,

    /// Ignore the PDF outline, internal links and tables of contents.
    #[arg(long)]
    no_navigation: bool,

    /// Do not turn annotations into Word comments.
    #[arg(long)]
    no_comments: bool,

    /// Keep vector figures as pictures only (no editable shapes).
    #[arg(long)]
    no_shapes: bool,

    /// Do not turn scans upright or straighten skewed scans before OCR.
    #[arg(long)]
    no_straighten: bool,

    /// Do not recognise text in pictures (used as their alternative text).
    #[arg(long)]
    no_picture_text: bool,

    /// Worker threads for OCR and layout (default: number of CPUs, at most 8).
    #[arg(long)]
    threads: Option<usize>,

    /// Correct text in the PDF itself instead of converting it: replaces every
    /// occurrence of OLD with NEW (repeatable) and writes the corrected PDF to
    /// --output (default: `<input>-edited.pdf`).
    #[arg(long = "replace", value_name = "OLD=NEW")]
    replace: Vec<String>,

    /// Fill in a form field of the PDF: sets field NAME (its full name) to
    /// VALUE (repeatable; check boxes take on/off, choices one of their
    /// options) and writes the PDF like --replace.
    #[arg(long = "fill", value_name = "NAME=VALUE")]
    fill: Vec<String>,

    /// With --replace: only occurrences with the same upper and lower case.
    #[arg(long)]
    match_case: bool,

    /// With --replace: only whole words.
    #[arg(long)]
    whole_word: bool,

    /// With --replace: OLD is a regular expression; NEW can use its groups
    /// as $1, ${2}.
    #[arg(long)]
    regex: bool,

    /// Check the spelling of the PDF's text with the installed Hunspell
    /// dictionaries and list the unknown words with suggestions (nothing is
    /// converted or written).
    #[arg(long)]
    spell_check: bool,

    /// Try a fixed set of edits (replace a word, lengthen a line, bold, move,
    /// delete, insert, footer, highlight, rewrite a paragraph) on each input,
    /// each on a copy, and print one JSON line per edit with its quality
    /// score and whether the page reads as meant (nothing is converted).
    /// The copies go in --output (a directory) or a temporary one.
    #[arg(long)]
    edit_trials: bool,

    /// Compare this older PDF with the input (the newer one) and print what
    /// changed, page by page: words added, removed or changed, pictures and
    /// drawings that changed, pages added or removed. With --output (a .pdf)
    /// also write a copy of the input with the changes marked as comments.
    #[arg(long, value_name = "OLD")]
    compare: Option<PathBuf>,

    /// Check what screen readers get from each input: title, language, tags,
    /// pictures without alternative text, skipped headings, untagged text
    /// (nothing is converted).
    #[arg(long)]
    accessibility: bool,

    /// Tag an untagged PDF for accessibility (paragraphs, headings, lists,
    /// tables, pictures, links; headers, footers and drawings as artifacts)
    /// and write it to --output (default `<input>-tagged.pdf`).
    #[arg(long)]
    auto_tag: bool,

    /// Check each input against PDF/UA-1 (the accessible PDF standard): the
    /// requirements a program can test, with what --pdfua would fix itself
    /// (nothing is converted). Fails when a requirement is not met.
    #[arg(long)]
    pdfua_check: bool,

    /// Check each input's digital signatures: whether the signed content is
    /// unchanged, the signature was made with its certificate's key, and
    /// the file was changed after signing. Fails when one is invalid. Trust
    /// in the certificate (who issued it, revocation) is not checked.
    #[arg(long)]
    verify_signatures: bool,

    /// Sign the PDF with the key and certificate in a PKCS #12 file
    /// (.p12/.pfx), as a PAdES signature over the whole file, written as an
    /// update so earlier signatures stay valid; to --output (default
    /// `<input>-signed.pdf`). Invisible unless --sign-box is given.
    #[arg(long, value_name = "P12")]
    sign: Option<PathBuf>,

    /// Make the PDF smaller, written to --output (default `<input>-small.pdf`):
    /// lossless (unused objects, duplicates, compression, thumbnails),
    /// medium (also pictures at 150 dpi, photos as JPEG quality 80; the
    /// default) or strong (96 dpi, quality 60, for e-mail).
    #[arg(long, value_name = "LEVEL", num_args = 0..=1, default_missing_value = "medium")]
    shrink: Option<String>,

    /// With --shrink: scale pictures down to this many pixels per inch.
    #[arg(long, value_name = "DPI")]
    image_dpi: Option<f32>,

    /// With --shrink: JPEG quality (1–100) for photos.
    #[arg(long, value_name = "Q")]
    jpeg_quality: Option<u8>,

    /// Add a form field (repeatable), written to --output (default
    /// `<input>-form.pdf`): KIND[+FLAGS]:NAME[/EXPORT]@PAGE:X,Y,W,H[=VALUE].
    /// KIND is text, check, radio, combo, list or signature (an empty field
    /// to sign later, e.g. with --sign and --sign-field); FLAGS are multiline,
    /// required, readonly and editable; EXPORT is a check box's or radio
    /// button's value when selected (radio buttons with one NAME are one
    /// choice); the box is in fractions of the page from its top left; VALUE
    /// is the starting text or choice ("on" selects a button). Example:
    /// text+required:Name@1:0.1,0.8,0.35,0.03
    #[arg(long = "add-field", value_name = "FIELD")]
    add_field: Vec<String>,

    /// With --add-field: the choices of a combo or list box (repeatable).
    #[arg(long = "field-choices", value_name = "NAME=A|B|C")]
    field_choices: Vec<String>,

    /// With --sign: the PKCS #12 file's password (or set PDF2WORD_SIGN_PASSWORD).
    #[arg(long, value_name = "PASSWORD")]
    sign_password: Option<String>,

    /// With --sign: why it is signed ("Approved").
    #[arg(long, value_name = "TEXT")]
    sign_reason: Option<String>,

    /// With --sign: where it is signed.
    #[arg(long, value_name = "TEXT")]
    sign_location: Option<String>,

    /// With --sign: the signature field's name (default Signature1, …).
    #[arg(long, value_name = "NAME")]
    sign_field: Option<String>,

    /// With --sign: show the signature on page N in a box at X,Y of size W×H,
    /// all fractions of the page from its top left, e.g. 1:0.55,0.85,0.4,0.08.
    #[arg(long, value_name = "N:X,Y,W,H")]
    sign_box: Option<String>,

    /// Make the PDF a PDF/UA-1 document: fix what needs no person (marks,
    /// metadata, tab order, fonts not embedded …) and, if nothing is left,
    /// write it to --output (default `<input>-ua.pdf`) marked as PDF/UA-1.
    /// With --auto-tag, --title and --doc-lang it tags it first.
    #[arg(long)]
    pdfua: bool,

    /// Make scanned pages searchable: recognise them (OCR, with --lang,
    /// --ocr-dpi, --pages) and put the text over the scan as an invisible
    /// layer, so it can be searched, selected and copied while the pages
    /// look exactly as before. Pages that already have text are left alone.
    /// Writes --output (default `<input>-searchable.pdf`).
    #[arg(long)]
    searchable: bool,

    /// With --auto-tag (or alone, writing a PDF): the document's title.
    #[arg(long, value_name = "TEXT")]
    title: Option<String>,

    /// With --auto-tag (or alone, writing a PDF): the document's language, e.g. en-US.
    #[arg(long, value_name = "LANG")]
    doc_lang: Option<String>,

    /// Alternative text for a picture (or formula) of a tagged PDF, N
    /// counting them from 1 in the order --accessibility lists them, e.g.
    /// `--alt "1=Company logo"`. Repeat for more; with --auto-tag, they are
    /// those it tagged.
    #[arg(long, value_name = "N=TEXT")]
    alt: Vec<String>,

    /// With --replace/--fill: render each edited page before and after and
    /// report anything that changed outside the edited text (and text that
    /// moved), with a score; fails when the score is under 99.
    #[arg(long)]
    check: bool,

    /// With --replace: keep the earlier revisions in the file (an incremental
    /// update, faster for big files) instead of rewriting it without them.
    #[arg(long)]
    keep_history: bool,

    /// Join the input PDFs into one (--output, a .pdf file) instead of converting.
    #[arg(long)]
    merge: bool,

    /// Write these pages (1-based, e.g. `1-3,7`) to a new PDF (--output) instead of converting.
    #[arg(long, value_name = "PAGES")]
    extract_pages: Option<String>,

    /// Split the PDF into files of this many pages (in --output, a folder; default: next to the PDF).
    #[arg(long, value_name = "N")]
    split: Option<usize>,

    /// Remove these pages (writes a PDF, like --replace).
    #[arg(long, value_name = "PAGES")]
    delete_pages: Option<String>,

    /// Turn pages clockwise, e.g. `2-4:90` or `1:180` (repeatable; writes a PDF).
    #[arg(long, value_name = "PAGES:DEGREES")]
    rotate: Vec<String>,

    /// Put the pages in this order, e.g. `3,1,2,4-` (pages not listed are left out; writes a PDF).
    #[arg(long, value_name = "PAGES")]
    page_order: Option<String>,

    /// Path to the PDFium shared library (file or directory).
    #[arg(long)]
    pdfium: Option<PathBuf>,

    /// Only print warnings and errors.
    #[arg(short, long)]
    quiet: bool,
}

/// Operations that write PDFs instead of converting.
fn pdf_tools(args: &Args) -> anyhow::Result<()> {
    use pdf2word_core::pages;
    let pw = args.password.as_deref();
    let is_pdf = |p: &std::path::Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if args.merge {
        let output = args.output.clone().ok_or_else(|| anyhow::anyhow!("--merge needs --output (a .pdf file)"))?;
        if !is_pdf(&output) {
            bail!("--merge writes a PDF file: {}", output.display());
        }
        let inputs: Vec<(PathBuf, Option<String>)> = args.inputs.iter().map(|p| (p.clone(), args.password.clone())).collect();
        pages::merge(&inputs, &output)?;
        log::info!("wrote {} ({} files joined)", output.display(), inputs.len());
        return Ok(());
    }
    let [input] = args.inputs.as_slice() else { bail!("this works on one PDF at a time") };
    let total = pdf2word_core::inspect(input, pw, args.pdfium.as_deref())?.pages;
    if let Some(n) = args.split {
        let dir = args.output.clone().unwrap_or_else(|| input.parent().map(PathBuf::from).unwrap_or_default());
        std::fs::create_dir_all(&dir)?;
        let parts = pages::split(input, pw, n, &dir)?;
        log::info!("wrote {} file(s) to {}", parts.len(), dir.display());
        return Ok(());
    }
    if let Some(spec) = &args.extract_pages {
        let output = args.output.clone().ok_or_else(|| anyhow::anyhow!("--extract-pages needs --output (a .pdf file)"))?;
        let list = pdf2word_core::parse_page_range(spec, total)?;
        pages::extract(input, pw, &list, &output)?;
        log::info!("wrote {} ({} page(s))", output.display(), list.len());
        return Ok(());
    }
    let output = args.output.clone().unwrap_or_else(|| {
        let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into());
        input.with_file_name(format!("{stem}-edited.pdf"))
    });
    if !is_pdf(&output) {
        bail!("the output is a PDF file: {}", output.display());
    }
    let total_pages = total;
    let tmp = std::env::temp_dir().join(format!("pdf2word-edit-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let mut current = input.clone();
    let mut total = 0;
    let mut pairs = Vec::new();
    for pair in &args.replace {
        let Some((old, new)) = pair.split_once('=') else { bail!("--replace expects OLD=NEW, got '{pair}'") };
        if old.is_empty() {
            bail!("--replace: nothing to find in '{pair}'");
        }
        pairs.push((old, new));
    }
    let opts = pdf2word_core::edit::FindOptions { match_case: args.match_case, whole_word: args.whole_word, regex: args.regex };
    // Scanned pages first, all the replacements at once: their lines are
    // recognised and the changed words rewritten in the picture, each line
    // once (finding in an OCR layer would only change the invisible text).
    let (scanned, in_scans) = if pairs.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let (edits, in_scans, scanned) = pdf2word_core::edit::scan_replace(&current, pw, &pairs, opts, &[], &args.lang, args.pdfium.as_deref())?;
        if !edits.is_empty() {
            let next = tmp.join("scans.pdf");
            let report = pdf2word_core::edit::apply_edits(&current, pw, &edits, &next, args.pdfium.as_deref())?;
            for note in report.notes {
                log::warn!("{note}");
            }
            if args.check {
                check(&current, &next, pw, &edits, args, "scanned pages")?;
            }
            current = next;
        }
        (scanned, in_scans)
    };
    for (i, (old, new)) in pairs.iter().copied().enumerate() {
        let next = tmp.join(format!("step{i}.pdf"));
        let matches: Vec<_> = pdf2word_core::edit::find_text(&current, pw, old, opts, args.pdfium.as_deref())?.into_iter().filter(|m| !scanned.contains(&m.page)).collect();
        let n = matches.len() + in_scans[i];
        if !matches.is_empty() {
            let edits = pdf2word_core::edit::match_edits(&current, pw, &matches, new, &Default::default(), args.pdfium.as_deref())?;
            let report = pdf2word_core::edit::apply_edits(&current, pw, &edits, &next, args.pdfium.as_deref())?;
            for note in report.notes {
                log::warn!("{note}");
            }
            if args.check {
                check(&current, &next, pw, &edits, args, &format!("'{old}' → '{new}'"))?;
            }
        }
        if !args.quiet {
            log::info!("'{old}' → '{new}': {n} occurrence(s) replaced");
        }
        total += n;
        if !matches.is_empty() {
            current = next;
        }
    }
    if !args.fill.is_empty() {
        let fields = pdf2word_core::edit::annotation_texts(&current, pw, None)?;
        let mut edits = Vec::new();
        for pair in &args.fill {
            let Some((name, value)) = pair.split_once('=') else { bail!("--fill expects NAME=VALUE, got '{pair}'") };
            let Some(f) = fields.iter().find(|f| f.name == name) else {
                let names: std::collections::BTreeSet<&str> = fields.iter().map(|f| f.name.as_str()).filter(|n| !n.is_empty()).collect();
                bail!("no form field '{name}' (fields: {})", names.into_iter().collect::<Vec<_>>().join(", "));
            };
            edits.push(pdf2word_core::edit::TextEdit::AnnotationText { page: f.page, annot: f.annot, text: value.to_string() });
        }
        let next = tmp.join("fill.pdf");
        let report = pdf2word_core::edit::apply_edits(&current, pw, &edits, &next, args.pdfium.as_deref())?;
        for note in report.notes {
            log::warn!("{note}");
        }
        if args.check {
            check(&current, &next, pw, &edits, args, "--fill")?;
        }
        total += edits.len();
        current = next;
    }
    // Page operations, after the text changes.
    let mut ops = Vec::new();
    for r in &args.rotate {
        let Some((pages_spec, deg)) = r.rsplit_once(':') else { bail!("--rotate expects PAGES:DEGREES, got '{r}'") };
        let degrees: i32 = deg.trim().parse().with_context(|| format!("invalid angle in '{r}'"))?;
        ops.push(pages::PageOp::Rotate { pages: pdf2word_core::parse_page_range(pages_spec, total_pages)?, degrees });
    }
    if let Some(spec) = &args.page_order {
        ops.push(pages::PageOp::Reorder { order: pdf2word_core::parse_page_range(spec, total_pages)? });
    }
    if let Some(spec) = &args.delete_pages {
        let mut del = pdf2word_core::parse_page_range(spec, total_pages)?;
        // Page numbers refer to the order after --page-order.
        if let Some(pages::PageOp::Reorder { order }) = ops.last() {
            del.retain(|p| *p < order.len());
        }
        ops.push(pages::PageOp::Delete { pages: del });
    }
    if !ops.is_empty() {
        let next = tmp.join("pages.pdf");
        pages::apply_page_ops(&current, pw, &ops, &next)?;
        current = next;
        total += ops.len();
    }
    if args.keep_history || total == 0 {
        std::fs::copy(&current, &output).with_context(|| format!("cannot write {}", output.display()))?;
    } else {
        pdf2word_core::edit::compact(&current, pw, &output, args.pdfium.as_deref())?;
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if !args.quiet {
        log::info!("wrote {} ({total} change(s))", output.display());
    }
    Ok(())
}

/// Lists the words of each input the dictionaries do not know.
/// Checks that the edits from `before` to `after` changed nothing else.
fn check(before: &Path, after: &Path, pw: Option<&str>, edits: &[pdf2word_core::edit::TextEdit], args: &Args, what: &str) -> anyhow::Result<()> {
    let q = pdf2word_core::edit::check_edits(before, after, pw, edits, args.pdfium.as_deref())?;
    for p in &q.pages {
        let pct = |r: &[f32; 4]| format!("{:.0}%,{:.0}% {:.0}×{:.0}%", r[0] * 100.0, r[1] * 100.0, r[2] * 100.0, r[3] * 100.0);
        if !p.unexpected.is_empty() {
            log::warn!("{what}: page {} also changed at {}", p.page + 1, p.unexpected.iter().map(pct).collect::<Vec<_>>().join("; "));
        }
        if !p.text_moved.is_empty() {
            log::warn!("{what}: page {}: text moved or changed: {}", p.page + 1, p.text_moved.join(" | "));
        }
    }
    if !args.quiet {
        println!("{what}: edit quality {:.1}/100 ({} page(s) checked)", q.score, q.pages.len());
    }
    if q.score < 99.0 {
        bail!("{what}: the edit changed more than the edited text (score {:.1})", q.score);
    }
    Ok(())
}

fn shrink(args: &Args) -> anyhow::Result<()> {
    let level = args.shrink.as_deref().unwrap_or("medium");
    let mut opts = pdf2word_core::edit::ShrinkOptions::preset(level).ok_or_else(|| anyhow::anyhow!("--shrink is lossless, medium or strong, not {level}"))?;
    if let Some(dpi) = args.image_dpi {
        if !(10.0..=2400.0).contains(&dpi) {
            bail!("--image-dpi takes 10 to 2400");
        }
        opts.image_dpi = Some(dpi);
        opts.lossy = true;
    }
    if let Some(q) = args.jpeg_quality {
        if !(1..=100).contains(&q) {
            bail!("--jpeg-quality takes 1 to 100");
        }
        opts.jpeg_quality = q;
    }
    for input in &args.inputs {
        let output = match (&args.output, args.inputs.len()) {
            (Some(o), 1) => o.clone(),
            (Some(dir), _) if dir.is_dir() => dir.join(format!("{}-small.pdf", input.file_stem().unwrap_or_default().to_string_lossy())),
            (Some(_), _) => bail!("with several files, --output is a folder"),
            (None, _) => input.with_file_name(format!("{}-small.pdf", input.file_stem().unwrap_or_default().to_string_lossy())),
        };
        let r = pdf2word_core::edit::shrink_pdf(input, args.password.as_deref(), &output, &opts, args.pdfium.as_deref())?;
        println!("{}: {}", input.display(), r.summary());
        for n in &r.notes {
            println!("  {n}");
        }
        println!("  wrote {}", output.display());
    }
    Ok(())
}

/// "KIND[+FLAGS]:NAME[/EXPORT]@PAGE:X,Y,W,H[=VALUE]" → a field.
fn parse_field(spec: &str) -> anyhow::Result<pdf2word_core::edit::NewField> {
    use pdf2word_core::edit::{FieldKind, NewField};
    let bad = |why: &str| anyhow::anyhow!("--add-field {spec}: {why} (KIND[+FLAGS]:NAME[/EXPORT]@PAGE:X,Y,W,H[=VALUE])");
    let (head, value) = match spec.split_once('=') {
        Some((h, v)) => (h, v.to_string()),
        None => (spec, String::new()),
    };
    let (kind, rest) = head.split_once(':').ok_or_else(|| bad("no kind"))?;
    let mut parts = kind.split('+');
    let kind = FieldKind::parse(parts.next().unwrap_or_default()).ok_or_else(|| bad("the kind is text, check, radio, combo, list or signature"))?;
    let mut f = NewField { kind, value, ..Default::default() };
    for flag in parts {
        match flag.trim().to_lowercase().as_str() {
            "multiline" => f.multiline = true,
            "required" => f.required = true,
            "readonly" | "read-only" => f.read_only = true,
            "editable" => f.editable = true,
            other => return Err(bad(&format!("unknown flag {other}"))),
        }
    }
    let (name, place) = rest.rsplit_once('@').ok_or_else(|| bad("no @PAGE:X,Y,W,H"))?;
    let (name, export) = name.split_once('/').unwrap_or((name, ""));
    f.name = name.trim().to_string();
    f.export = export.trim().to_string();
    let (page, rect) = place.split_once(':').ok_or_else(|| bad("no page"))?;
    let page: usize = page.trim().parse().ok().filter(|p| *p > 0).ok_or_else(|| bad("pages count from 1"))?;
    let v: Vec<f32> = rect.split(',').map(|x| x.trim().parse::<f32>()).collect::<Result<_, _>>().map_err(|_| bad("the box is four numbers"))?;
    if v.len() != 4 || v.iter().any(|x| !(0.0..=1.0).contains(x)) {
        return Err(bad("the box is four fractions of the page"));
    }
    f.page = page - 1;
    f.rect = [v[0], v[1], v[2], v[3]];
    Ok(f)
}

fn add_fields(args: &Args) -> anyhow::Result<()> {
    let [input] = args.inputs.as_slice() else { bail!("this works on one PDF at a time") };
    let output = args.output.clone().unwrap_or_else(|| input.with_file_name(format!("{}-form.pdf", input.file_stem().unwrap_or_default().to_string_lossy())));
    if output.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
        bail!("the output is a PDF file: {}", output.display());
    }
    let mut fields = args.add_field.iter().map(|s| parse_field(s)).collect::<anyhow::Result<Vec<_>>>()?;
    for c in &args.field_choices {
        let (name, list) = c.split_once('=').ok_or_else(|| anyhow::anyhow!("--field-choices takes NAME=A|B|C, not {c}"))?;
        let f = fields.iter_mut().find(|f| f.name == name.trim()).ok_or_else(|| anyhow::anyhow!("--field-choices {name}: no --add-field with that name"))?;
        f.options = list.split('|').map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
    }
    let names = pdf2word_core::edit::add_form_fields(input, args.password.as_deref(), &fields, &output, args.pdfium.as_deref())?;
    println!("added {} field(s): {}", names.len(), names.join(", "));
    println!("wrote {}", output.display());
    Ok(())
}

fn sign(args: &Args) -> anyhow::Result<()> {
    let [input] = args.inputs.as_slice() else { bail!("this works on one PDF at a time") };
    let output = args.output.clone().unwrap_or_else(|| input.with_file_name(format!("{}-signed.pdf", input.file_stem().unwrap_or_default().to_string_lossy())));
    if output.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
        bail!("the output is a PDF file: {}", output.display());
    }
    let visible = match &args.sign_box {
        Some(b) => {
            let bad = || anyhow::anyhow!("--sign-box takes N:X,Y,W,H (page, then fractions of the page), not {b}");
            let (page, rect) = b.split_once(':').ok_or_else(bad)?;
            let page: usize = page.trim().parse().map_err(|_| bad())?;
            let v: Vec<f32> = rect.split(',').map(|x| x.trim().parse::<f32>()).collect::<Result<_, _>>().map_err(|_| bad())?;
            if page == 0 || v.len() != 4 || v.iter().any(|x| !(0.0..=1.0).contains(x)) {
                return Err(bad());
            }
            Some((page - 1, [v[0], v[1], v[2], v[3]]))
        }
        None => None,
    };
    let opts = pdf2word_core::edit::SignOptions {
        certificate: args.sign.clone().unwrap_or_default(),
        certificate_password: args.sign_password.clone().or_else(|| std::env::var("PDF2WORD_SIGN_PASSWORD").ok()).unwrap_or_default(),
        field: args.sign_field.clone(),
        reason: args.sign_reason.clone().unwrap_or_default(),
        location: args.sign_location.clone().unwrap_or_default(),
        contact: String::new(),
        visible,
    };
    let c = pdf2word_core::edit::sign_pdf(input, args.password.as_deref(), &output, &opts)?;
    println!("{}", c.summary());
    println!("wrote {}", output.display());
    Ok(())
}

fn tag_pdf(args: &Args) -> anyhow::Result<()> {
    use pdf2word_core::edit::{apply_access, auto_tag, AccessChange};
    let [input] = args.inputs.as_slice() else { bail!("this works on one PDF at a time") };
    let pw = args.password.as_deref();
    let suffix = if args.pdfua { "ua" } else { "tagged" };
    let output = args.output.clone().unwrap_or_else(|| input.with_file_name(format!("{}-{suffix}.pdf", input.file_stem().unwrap_or_default().to_string_lossy())));
    if output.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
        bail!("the output is a PDF file: {}", output.display());
    }
    let mut changes = Vec::new();
    if let Some(t) = &args.title {
        changes.push(AccessChange::Title(t.clone()));
    }
    if let Some(l) = &args.doc_lang {
        changes.push(AccessChange::Language(l.clone()));
    }
    let mut source = input.clone();
    if args.auto_tag {
        let r = auto_tag(input, pw, args.doc_lang.as_deref(), &output, args.pdfium.as_deref())?;
        if !args.quiet {
            log::info!(
                "Tagged {} paragraph(s), {} heading(s), {} list(s), {} table(s), {} picture(s), {} link(s); {} artifact(s){}",
                r.paragraphs,
                r.headings,
                r.lists,
                r.tables,
                r.figures,
                r.links,
                r.artifacts,
                if r.skipped > 0 { format!("; {} text run(s) left untagged", r.skipped) } else { String::new() }
            );
        }
        source = output.clone();
    }
    if !args.alt.is_empty() {
        let info = pdf2word_core::edit::accessibility(&source, pw, args.pdfium.as_deref())?;
        let pictures: Vec<usize> = info.elements.iter().filter(|e| matches!(e.role.as_str(), "Figure" | "Formula")).map(|e| e.id).collect();
        for a in &args.alt {
            let (n, text) = a.split_once('=').ok_or_else(|| anyhow::anyhow!("--alt takes N=TEXT, not {a}"))?;
            let n: usize = n.trim().parse().map_err(|_| anyhow::anyhow!("--alt: {n} is not a picture number"))?;
            let elem = *pictures.get(n.wrapping_sub(1)).ok_or_else(|| anyhow::anyhow!("--alt: there is no picture {n} ({} tagged)", pictures.len()))?;
            changes.push(AccessChange::Alt { elem, text: text.to_string() });
        }
    }
    if !changes.is_empty() {
        let tmp = output.with_extension("access.pdf");
        apply_access(&source, pw, &changes, &tmp)?;
        std::fs::rename(&tmp, &output)?;
        source = output.clone();
    }
    if args.pdfua {
        let r = pdf2word_core::edit::mark_pdfua(&source, pw, &output, args.pdfium.as_deref())?;
        if !r.passes() {
            print!("{}", r.report());
            let what = if args.auto_tag { "tagged" } else { "changed" };
            let kept = if source == output { format!(" (the {what} PDF is in {}, not marked)", output.display()) } else { String::new() };
            bail!("not marked as PDF/UA-1: {} problem(s) need a person (see above){kept}", r.left_for_people());
        }
        if !args.quiet {
            for f in &r.fixed {
                log::info!("Fixed: {f}");
            }
            log::info!("Marked as PDF/UA-1");
        }
    }
    if !args.quiet {
        log::info!("Written to {}", output.display());
    }
    Ok(())
}

fn searchable(args: &Args) -> anyhow::Result<()> {
    use pdf2word_core::edit::{make_searchable, SearchableOptions};
    let [input] = args.inputs.as_slice() else { bail!("this works on one PDF at a time") };
    let pw = args.password.as_deref();
    let output = args.output.clone().unwrap_or_else(|| input.with_file_name(format!("{}-searchable.pdf", input.file_stem().unwrap_or_default().to_string_lossy())));
    if output.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
        bail!("the output is a PDF file: {}", output.display());
    }
    let pages = match &args.pages {
        Some(spec) => Some(pdf2word_core::parse_page_range(spec, pdf2word_core::inspect(input, pw, args.pdfium.as_deref())?.pages)?),
        None => None,
    };
    let opts = SearchableOptions {
        language: args.lang.clone(),
        tessdata: args.tessdata.clone(),
        dpi: args.ocr_dpi.clamp(72.0, 600.0),
        pages,
        straighten: !args.no_straighten,
        threads: args.threads,
    };
    let quiet = args.quiet;
    let r = make_searchable(input, pw, &output, &opts, args.pdfium.as_deref(), &mut |done, total| {
        if !quiet && done > 0 {
            log::info!("Recognised {done} of {total} scanned page(s)");
        }
    })?;
    if !quiet {
        for n in &r.notes {
            log::warn!("{n}");
        }
        let list = |p: &[usize]| p.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
        if !r.pages.is_empty() {
            log::info!("{} word(s) made searchable on page(s) {} ({})", r.words, list(&r.pages), r.language);
        }
        if !r.empty.is_empty() {
            log::warn!("No text found on scanned page(s) {}", list(&r.empty));
        }
        if !r.with_text.is_empty() {
            log::info!("Page(s) with text already, left as they were: {}", list(&r.with_text));
        }
        log::info!("Written to {}", output.display());
    }
    Ok(())
}

fn compare(args: &Args, old: &Path) -> anyhow::Result<()> {
    let [new] = args.inputs.as_slice() else { bail!("--compare takes one input (the newer PDF)") };
    let pw = args.password.as_deref();
    let cmp = pdf2word_core::edit::compare_pdfs(old, pw, new, pw, args.pdfium.as_deref())?;
    print!("{}", cmp.report());
    if let Some(out) = &args.output {
        let n = pdf2word_core::edit::mark_changes(new, pw, &cmp, out, args.pdfium.as_deref())?;
        if !args.quiet {
            log::info!("{n} comment(s) written to {}", out.display());
        }
    }
    Ok(())
}

fn edit_trials(args: &Args) -> anyhow::Result<()> {
    let temp = std::env::temp_dir().join(format!("pdf2word-trials-{}", std::process::id()));
    let work = args.output.clone().unwrap_or_else(|| temp.clone());
    let mut failed = 0;
    for input in &args.inputs {
        let trials = match pdf2word_core::edit::edit_trials(input, args.password.as_deref(), &work, args.pdfium.as_deref()) {
            Ok(t) => t,
            Err(e) => {
                println!("{}", serde_json::json!({ "file": input.display().to_string(), "error": format!("{e:#}") }));
                failed += 1;
                continue;
            }
        };
        if trials.is_empty() {
            println!("{}", serde_json::json!({ "file": input.display().to_string(), "skipped": "no page with enough plain text" }));
        }
        for t in &trials {
            failed += usize::from(!t.passed());
            println!(
                "{}",
                serde_json::json!({ "file": input.display().to_string(), "edit": t.name, "page": t.page + 1, "ok": t.ok, "error": t.error,
                    "score": (t.score as f64 * 10.0).round() / 10.0, "text_ok": t.text_ok, "passed": t.passed(), "seconds": (t.seconds as f64 * 100.0).round() / 100.0, "notes": t.notes })
            );
        }
    }
    if args.output.is_none() {
        let _ = std::fs::remove_dir_all(&temp);
    }
    if !args.quiet {
        log::info!("{failed} edit trial(s) fell short");
    }
    Ok(())
}

fn spell_check(args: &Args) -> anyhow::Result<()> {
    for input in &args.inputs {
        let report = pdf2word_core::edit::spell_check(input, args.password.as_deref(), None, &[], args.pdfium.as_deref())?;
        for m in &report.misspellings {
            let f = &m.found;
            println!("{}:{}: {} — …{}[{}]{}… → {}", input.display(), f.page + 1, f.found, f.before, f.found, f.after, if m.suggestions.is_empty() { "(no suggestion)".to_string() } else { m.suggestions.join(", ") });
        }
        for lang in &report.missing_dictionaries {
            log::warn!("{}: no dictionary for text in '{lang}' (install a Hunspell dictionary or set PDF2WORD_DICTIONARIES)", input.display());
        }
        if !args.quiet {
            log::info!("{}: {} unknown word(s)", input.display(), report.misspellings.len());
        }
    }
    Ok(())
}

fn main() {
    pdf2word_core::ocr::limit_openmp_threads();
    let args = Args::parse();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(if args.quiet || args.json { "warn" } else { "info" }))
        .format_timestamp(None)
        .format_target(false)
        .init();
    if let Err(e) = run(args) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(args: Args) -> anyhow::Result<()> {
    let page_tools = args.merge || args.split.is_some() || args.extract_pages.is_some() || args.delete_pages.is_some() || !args.rotate.is_empty() || args.page_order.is_some();
    if args.spell_check {
        return spell_check(&args);
    }
    if args.edit_trials {
        return edit_trials(&args);
    }
    if let Some(old) = &args.compare {
        return compare(&args, old);
    }
    if args.pdfua_check {
        let mut failed = 0;
        for input in &args.inputs {
            let r = pdf2word_core::edit::check_pdfua(input, args.password.as_deref(), args.pdfium.as_deref())?;
            failed += usize::from(!r.passes());
            if args.json {
                let issues: Vec<serde_json::Value> = r
                    .issues
                    .iter()
                    .map(|i| {
                        serde_json::json!({ "severity": if i.severity == pdf2word_core::edit::Severity::Error { "error" } else { "warning" },
                        "code": i.code, "message": i.message, "page": i.page.map(|p| p + 1), "fixable": i.fixable })
                    })
                    .collect();
                println!("{}", serde_json::json!({ "file": input.display().to_string(), "passes": r.passes(), "claimed": r.claimed, "errors": r.errors(), "issues": issues }));
                continue;
            }
            if args.inputs.len() > 1 {
                println!("== {}", input.display());
            }
            print!("{}", r.report());
        }
        if failed > 0 {
            bail!("{failed} file(s) do not meet PDF/UA-1");
        }
        return Ok(());
    }
    if args.verify_signatures {
        let mut bad = 0;
        for input in &args.inputs {
            let checks = pdf2word_core::edit::verify_signatures(input, args.password.as_deref())?;
            if args.json {
                let list: Vec<serde_json::Value> = checks
                    .iter()
                    .map(|c| {
                        serde_json::json!({ "field": c.field, "page": c.page.map(|p| p + 1), "signer": c.signer, "time": c.time, "reason": c.reason,
                        "location": c.location, "valid": c.valid(), "digest_ok": c.digest_ok, "signature_ok": c.signature_ok,
                        "covers_whole": c.covers_whole, "later_updates": c.later_updates, "hash": c.hash, "timestamped": c.timestamped,
                        "problem": c.problem, "certificate": c.certificate.as_ref().map(|k| serde_json::json!({ "subject": k.subject,
                        "organization": k.organization, "issuer": k.issuer, "not_before": k.not_before, "not_after": k.not_after, "self_signed": k.self_signed })) })
                    })
                    .collect();
                bad += checks.iter().filter(|c| !c.valid()).count();
                println!("{}", serde_json::json!({ "file": input.display().to_string(), "signatures": list }));
                continue;
            }
            if args.inputs.len() > 1 {
                println!("== {}", input.display());
            }
            if checks.is_empty() {
                println!("no signatures");
            }
            for c in &checks {
                println!("{}", c.summary());
                if let Some(cert) = &c.certificate {
                    println!("  certificate: {} (issued by {}, valid {} to {}{})", cert.subject, cert.issuer, cert.not_before, cert.not_after, if cert.self_signed { ", self-signed" } else { "" });
                }
                for (k, v) in [("reason", &c.reason), ("location", &c.location)] {
                    if !v.is_empty() {
                        println!("  {k}: {v}");
                    }
                }
                if !c.hash.is_empty() {
                    println!("  {} {}{}", c.sub_filter, c.hash, if c.timestamped { ", timestamped" } else { "" });
                }
                bad += usize::from(!c.valid());
            }
        }
        if bad > 0 {
            bail!("{bad} signature(s) are not valid");
        }
        return Ok(());
    }
    if args.shrink.is_some() {
        return shrink(&args);
    }
    if !args.add_field.is_empty() {
        return add_fields(&args);
    }
    if args.sign.is_some() {
        return sign(&args);
    }
    if args.accessibility {
        for input in &args.inputs {
            let info = pdf2word_core::edit::accessibility(input, args.password.as_deref(), args.pdfium.as_deref())?;
            if args.inputs.len() > 1 {
                println!("== {}", input.display());
            }
            print!("{}", info.report());
        }
        return Ok(());
    }
    if args.searchable {
        return searchable(&args);
    }
    if args.auto_tag || args.pdfua || args.title.is_some() || args.doc_lang.is_some() || !args.alt.is_empty() {
        return tag_pdf(&args);
    }
    if !args.replace.is_empty() || !args.fill.is_empty() || page_tools {
        return pdf_tools(&args);
    }
    let mut opts = ConvertOptions {
        layout_mode: args.mode,
        ocr_mode: args.ocr,
        ocr_dpi: args.ocr_dpi.clamp(72.0, 600.0),
        pages: args.pages.clone(),
        password: args.password.clone(),
        detect_headings: !args.no_headings,
        compensate_widths: !args.no_width_compensation,
        embed_fonts: !args.no_embed_fonts,
        headers_footers: !args.no_headers_footers,
        word_lists: !args.no_lists,
        footnotes: !args.no_footnotes,
        paragraph_styles: !args.no_styles,
        navigation: !args.no_navigation,
        straighten_scans: !args.no_straighten,
        picture_text: !args.no_picture_text,
        threads: args.threads,
        annotations: !args.no_comments,
        pdfium_path: args.pdfium.clone(),
        format: args.format,
        ..Default::default()
    };
    opts.ocr.language = args.lang.clone();
    opts.ocr.tessdata = args.tessdata.clone();
    opts.ocr.font = args.ocr_font.clone();
    opts.extract.extract_images = !args.no_images;
    opts.extract.rasterize_vector_graphics = !args.no_figures && !args.no_images;
    opts.layout.detect_tables = !args.no_tables;
    opts.extract.vector_shapes = !args.no_shapes;

    let cancel = CancelToken::new();
    install_ctrlc(cancel.clone());
    if let Some(dir) = &args.watch {
        return watch(dir, &args, &opts, &cancel);
    }
    let multi = args.inputs.len() > 1;
    if multi {
        if let Some(o) = &args.output {
            std::fs::create_dir_all(o).with_context(|| format!("cannot create {}", o.display()))?;
        }
    }

    let mut failures = 0;
    for input in &args.inputs {
        if !input.exists() {
            bail!("{} does not exist", input.display());
        }
        let ext = args.format.unwrap_or(OutputFormat::Docx).extension();
        let output = match (&args.output, multi) {
            (Some(o), false) => o.clone(),
            (Some(dir), true) => dir.join(input.with_extension(ext).file_name().unwrap()),
            (None, _) => input.with_extension(ext),
        };
        if let Err(e) = convert_file(input, &output, &opts, &cancel, &args) {
            failures += 1;
            if !multi && !args.json {
                return Err(e);
            }
        }
    }
    if failures > 0 {
        bail!("{failures} file(s) failed");
    }
    Ok(())
}

/// Converts one file, reporting it in the log or, with --json, as a JSON
/// object on standard output.
fn convert_file(input: &Path, output: &Path, opts: &ConvertOptions, cancel: &CancelToken, args: &Args) -> anyhow::Result<()> {
    let start = Instant::now();
    let quiet = args.quiet || args.json;
    let mut warnings: Vec<String> = Vec::new();
    let result = convert(input, output, opts, Some(cancel), &mut |p| match p {
        Progress::Opened { pages } if !quiet => log::info!("{}: {pages} page(s)", input.display()),
        Progress::PageOcr { page } if !quiet => log::info!("  page {page}: running OCR"),
        Progress::PageDone { page, done, total, ocr } if !quiet => {
            log::info!("  page {page} done ({done}/{total}){}", if ocr { " [OCR]" } else { "" })
        }
        Progress::Warning(w) => {
            if !args.json {
                log::warn!("{w}");
            }
            warnings.push(w);
        }
        _ => {}
    });
    let secs = start.elapsed().as_secs_f32();
    let format = opts.format.unwrap_or_else(|| OutputFormat::from_path(output));
    if args.json {
        let record = match &result {
            Ok(r) => serde_json::json!({
                "input": input.display().to_string(), "output": output.display().to_string(), "format": format.extension(), "ok": true,
                "pages": r.pages, "paragraphs": r.paragraphs, "tables": r.tables, "images": r.images,
                "ocr_pages": r.ocr_pages.iter().map(|p| p + 1).collect::<Vec<_>>(), "ocr_language": r.ocr_language,
                "embedded_fonts": r.embedded_fonts, "running_heads": r.running_heads, "warnings": warnings,
                "seconds": (secs as f64 * 100.0).round() / 100.0,
            }),
            Err(e) => serde_json::json!({
                "input": input.display().to_string(), "output": output.display().to_string(), "format": format.extension(), "ok": false,
                "error": format!("{e:#}"), "seconds": (secs as f64 * 100.0).round() / 100.0,
            }),
        };
        println!("{record}");
    }
    match result {
        Ok(r) => {
            if !quiet {
                log::info!(
                    "wrote {} ({} pages, {} paragraphs, {} tables, {} images{}{}{}) in {:.1}s",
                    output.display(),
                    r.pages,
                    r.paragraphs,
                    r.tables,
                    r.images,
                    if r.ocr_pages.is_empty() { String::new() } else { format!(", OCR on {} page(s)", r.ocr_pages.len()) },
                    if r.embedded_fonts.is_empty() { String::new() } else { format!(", embedded fonts: {}", r.embedded_fonts.join(", ")) },
                    r.running_heads.as_ref().map(|h| format!(", {h}")).unwrap_or_default(),
                    secs
                );
            }
            Ok(())
        }
        Err(e) => {
            if !args.json {
                log::error!("{}: {e:#}", input.display());
            }
            Err(e)
        }
    }
}

/// Converts the PDFs put into a folder as they arrive, until Ctrl-C (or,
/// with --once, those waiting there now).
fn watch(dir: &Path, args: &Args, opts: &ConvertOptions, cancel: &CancelToken) -> anyhow::Result<()> {
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    if let Some(o) = &args.output {
        std::fs::create_dir_all(o).with_context(|| format!("cannot create {}", o.display()))?;
    }
    let format = args.format.unwrap_or(OutputFormat::Docx);
    let opts = ConvertOptions { format: Some(format), pages: None, ..opts.clone() };
    let mut watcher = pdf2word_core::batch::Watcher::new(dir, args.output.as_deref(), format);
    let interval = std::time::Duration::from_secs_f32(args.interval.clamp(0.1, 3600.0));
    if !args.once {
        log::warn!("watching {} for PDFs (Ctrl-C to stop)", dir.display());
    }
    let (mut converted, mut failures) = (0usize, 0usize);
    for look in 0.. {
        for input in watcher.poll()? {
            if cancel.is_cancelled() {
                break;
            }
            let output = watcher.output_for(&input);
            match convert_file(&input, &output, &opts, cancel, args) {
                Ok(()) => converted += 1,
                Err(_) if cancel.is_cancelled() => break,
                Err(_) => failures += 1,
            }
            // A file that failed is tried again only once it changes.
            watcher.done(&input);
        }
        // Two looks find the files that are no longer being written.
        if cancel.is_cancelled() || (args.once && look >= 1) {
            break;
        }
        let until = Instant::now() + interval;
        while Instant::now() < until && !cancel.is_cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(50).min(interval));
        }
    }
    if !args.json && !args.quiet {
        log::info!("{converted} converted, {failures} failed");
    }
    if failures > 0 && args.once {
        bail!("{failures} file(s) failed");
    }
    Ok(())
}

/// Installs a Ctrl-C handler that cancels the conversion (Unix only; no-op elsewhere).
/// The handler only performs atomic operations, which keeps it async-signal-safe.
fn install_ctrlc(token: CancelToken) {
    #[cfg(unix)]
    {
        use std::sync::OnceLock;
        static TOKEN: OnceLock<CancelToken> = OnceLock::new();
        let _ = TOKEN.set(token);
        extern "C" fn on_sigint(_: i32) {
            if let Some(t) = TOKEN.get() {
                t.cancel();
            }
        }
        extern "C" {
            fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
        }
        unsafe {
            signal(2, on_sigint);
        }
    }
    #[cfg(not(unix))]
    let _ = token;
}
