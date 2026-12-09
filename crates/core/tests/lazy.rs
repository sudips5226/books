//! Editing reads a PDF on demand (only the pages edited, with what they use)
//! instead of loading the whole file. What it reads must be exactly what
//! lopdf would load, and an edit must come out the same either way.
//!
//! These tests are in a file of their own: one of them turns on
//! `PDF2WORD_FULL_LOAD` for its process, which would change how other tests
//! read files.

use pdf2word_core::robustness::{decompressed, mutate, Rng};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The tests change and read the same environment variable.
static ENV: Mutex<()> = Mutex::new(());

fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "pdf")).collect();
    out.sort();
    out
}

/// The objects read on demand compared with lopdf's whole load: the number
/// of objects that differ, are missing or are extra.
fn differences(path: &Path) -> Option<usize> {
    let full = lopdf::Document::load(path).ok()?;
    let lazy = pdf2word_core::edit::read_all_for_test(path)?;
    let mut diffs = 0;
    for (id, o) in &full.objects {
        // Object and cross-reference streams are containers: read through, not kept.
        let container = o.as_stream().is_ok_and(|s| s.dict.has_type(b"ObjStm") || s.dict.has_type(b"XRef"));
        match lazy.get(id) {
            Some(l) if l == o => {}
            None if container => {}
            _ => {
                diffs += 1;
                eprintln!("{}: object {id:?} differs from lopdf's", path.display());
            }
        }
    }
    diffs += lazy.keys().filter(|id| !full.objects.contains_key(id)).count();
    Some(diffs)
}

#[test]
fn objects_read_on_demand_are_lopdfs() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let work = std::env::temp_dir().join(format!("pdf2word-lazy-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let (mut compared, mut whole, mut bad) = (0, 0, Vec::new());
    for (i, path) in fixtures().iter().enumerate() {
        let mut paths = vec![path.clone()];
        // Damaged copies too: those read on demand must still match, the
        // rest are loaded whole.
        let raw = std::fs::read(path).unwrap();
        let plain = decompressed(&raw).unwrap_or_else(|| raw.clone());
        for k in 0..6u64 {
            let bytes = mutate(if k % 2 == 0 { &plain } else { &raw }, &mut Rng::new(7919 * i as u64 + k));
            let p = work.join(format!("{i}-{k}.pdf"));
            std::fs::write(&p, bytes).unwrap();
            paths.push(p);
        }
        for (j, p) in paths.iter().enumerate() {
            if lopdf::Document::load(p).is_err() {
                continue;
            }
            match differences(p) {
                Some(0) => compared += 1,
                Some(n) => bad.push(format!("{} (copy {j}): {n} objects", path.display())),
                None if j == 0 => {
                    whole += 1;
                    eprintln!("{} is loaded whole", path.display());
                }
                None => whole += 1,
            }
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    eprintln!("{compared} files read on demand like lopdf, {whole} loaded whole");
    assert!(bad.is_empty(), "read differently from lopdf: {bad:#?}");
    assert!(compared > fixtures().len(), "too few files were read on demand ({compared})");
}

/// An edited file's objects, without what changes from one edit to the
/// next: dates, and annotation names made from the time (and a count, so
/// their length, and with it where later objects start, can differ).
fn objects_without_times(path: &Path) -> (lopdf::Dictionary, std::collections::BTreeMap<lopdf::ObjectId, lopdf::Object>) {
    fn clean(d: &mut lopdf::Dictionary) {
        for key in [&b"M"[..], b"CreationDate", b"ModDate", b"NM"] {
            if d.get(key).is_ok_and(|v| v.as_str().is_ok()) {
                d.set(key, lopdf::Object::Null);
            }
        }
    }
    let doc = lopdf::Document::load(path).unwrap();
    let mut trailer = doc.trailer.clone();
    trailer.remove(b"ID");
    let mut objects = doc.objects;
    for o in objects.values_mut() {
        match o {
            lopdf::Object::Dictionary(d) => clean(d),
            lopdf::Object::Stream(s) => {
                clean(&mut s.dict);
                if s.dict.has_type(b"Metadata") {
                    s.content = xmp_without_times(&s.content);
                }
            }
            _ => {}
        }
    }
    (trailer, objects)
}

fn xmp_without_times(xmp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(xmp.len());
    let mut i = 0;
    while i < xmp.len() {
        if let Some(k) = [&b"<xmp:ModifyDate>"[..], b"<xmp:MetadataDate>"].into_iter().find(|k| xmp[i..].starts_with(k)) {
            out.extend_from_slice(k);
            i += k.len();
            while i < xmp.len() && xmp[i] != b'<' {
                i += 1;
            }
            continue;
        }
        out.push(xmp[i]);
        i += 1;
    }
    out
}

#[test]
fn edits_are_the_same_read_on_demand_or_whole() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = pdf2word_core::load_pdfium(None) {
        eprintln!("skipping: {e}");
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let root = std::env::temp_dir().join(format!("pdf2word-lazy-edits-{}", std::process::id()));
    let mut compared = 0;
    for name in ["report.pdf", "book.pdf", "annotated.pdf", "fonts.pdf", "tagged.pdf", "digitally-signed.pdf", "form-widgets.pdf", "twocol.pdf"] {
        let input = dir.join(name);
        let mut outputs = Vec::new();
        for whole in [false, true] {
            let work = root.join(if whole { "whole" } else { "lazy" }).join(name);
            std::fs::create_dir_all(&work).unwrap();
            if whole {
                std::env::set_var("PDF2WORD_FULL_LOAD", "1");
            }
            let trials = pdf2word_core::edit::edit_trials(&input, None, &work, None);
            std::env::remove_var("PDF2WORD_FULL_LOAD");
            let trials = trials.unwrap();
            let mut files: Vec<PathBuf> = std::fs::read_dir(&work).unwrap().filter_map(|e| e.ok().map(|e| e.path())).collect();
            files.sort();
            outputs.push((trials.iter().map(|t| (t.name, t.page, t.ok, t.text_ok, t.error.clone())).collect::<Vec<_>>(), files));
        }
        let (lazy, whole) = (&outputs[0], &outputs[1]);
        assert_eq!(lazy.0, whole.0, "{name}: the trials went differently");
        assert_eq!(lazy.1.len(), whole.1.len(), "{name}: different files written");
        for (a, b) in lazy.1.iter().zip(&whole.1) {
            assert_eq!(a.file_name(), b.file_name());
            if a.extension().is_some_and(|e| e == "pdf") {
                assert!(objects_without_times(a) == objects_without_times(b), "{}: edited differently when read on demand", a.display());
            }
            compared += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(compared > 20, "too few edits compared ({compared})");
}

/// A font program read for embedding: name, bytes, characters to glyphs.
type FontRead = (String, Vec<u8>, Vec<(char, u16)>);

/// What conversion reads from the PDF with lopdf (font programs to embed,
/// annotation colours and styles) is read on demand too: it must be what
/// the whole load gives, and so must the converted documents.
#[test]
fn conversions_read_the_same_on_demand_or_whole() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let read = |path: &Path| {
        let fonts: Vec<FontRead> = pdf2word_core::embed::read_pdf_fonts(path, None)
            .unwrap_or_default()
            .into_iter()
            .map(|f| {
                let mut map: Vec<(char, u16)> = f.unicode_to_gid.into_iter().collect();
                map.sort();
                (f.base_font, f.data, map)
            })
            .collect();
        let details = format!("{:?}", pdf2word_core::annots::read_details(path, None));
        (fonts, details)
    };
    let mut fonts = 0;
    for path in fixtures() {
        let lazy = read(&path);
        std::env::set_var("PDF2WORD_FULL_LOAD", "1");
        let whole = read(&path);
        std::env::remove_var("PDF2WORD_FULL_LOAD");
        assert!(lazy.0 == whole.0, "{}: fonts read differently on demand", path.display());
        assert_eq!(lazy.1, whole.1, "{}: annotations read differently on demand", path.display());
        fonts += lazy.0.len();
    }
    assert!(fonts > 5, "too few fonts compared ({fonts})");

    if let Err(e) = pdf2word_core::load_pdfium(None) {
        eprintln!("skipping the conversions: {e}");
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let root = std::env::temp_dir().join(format!("pdf2word-lazy-convert-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for name in ["fonts.pdf", "cff.pdf", "embedded.pdf", "annotated.pdf", "markup.pdf", "book.pdf"] {
        let mut outputs = Vec::new();
        for whole in [false, true] {
            let out = root.join(format!("{name}.{whole}.docx"));
            if whole {
                std::env::set_var("PDF2WORD_FULL_LOAD", "1");
            }
            let opts = pdf2word_core::ConvertOptions { ocr_mode: pdf2word_core::OcrMode::Never, ..Default::default() };
            let r = pdf2word_core::convert(&dir.join(name), &out, &opts, None, &mut |_| {});
            std::env::remove_var("PDF2WORD_FULL_LOAD");
            r.unwrap();
            outputs.push(std::fs::read(&out).unwrap());
        }
        assert!(outputs[0] == outputs[1], "{name}: converted differently when read on demand");
    }
    let _ = std::fs::remove_dir_all(&root);
}
