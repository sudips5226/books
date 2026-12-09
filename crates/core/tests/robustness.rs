//! Damaged copies of the fixtures must give errors, never panics (see
//! `pdf2word_core::robustness`). The cases come from fixed seeds, so a failure
//! can be replayed; the `fuzz` example runs many more.

use pdf2word_core::robustness::{decompressed, exercise, mutate, Depth, Rng};
use std::path::{Path, PathBuf};

fn pdfium() -> Option<PathBuf> {
    std::env::var_os("PDFIUM_DYNAMIC_LIB_PATH").map(PathBuf::from)
}

#[test]
fn damaged_pdfs_give_errors_not_panics() {
    if let Err(e) = pdf2word_core::load_pdfium(None) {
        eprintln!("skipping: {e}");
        return;
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let work = std::env::temp_dir().join(format!("pdf2word-robustness-{}", std::process::id()));
    let mut failures = Vec::new();
    let names = ["report.pdf", "annotated.pdf", "fonts.pdf", "structure.pdf", "tables.pdf", "rtl.pdf", "rotated.pdf", "invoice.pdf", "digitally-signed.pdf"];
    let (mut cases, mut calls, mut succeeded) = (0, 0, 0);
    for (i, name) in names.iter().enumerate() {
        let original = fixtures.join(name);
        let raw = std::fs::read(&original).unwrap();
        let plain = decompressed(&raw).unwrap_or_else(|| raw.clone());
        for k in 0..12u64 {
            let seed = 1000 * i as u64 + k;
            let base = if k % 2 == 0 { &plain } else { &raw };
            let bytes = mutate(base, &mut Rng::new(seed));
            let case = work.join(format!("{name}-{seed}.pdf"));
            std::fs::create_dir_all(&work).unwrap();
            std::fs::write(&case, &bytes).unwrap();
            // Every fourth case also converts, runs the edit trials, tags
            // and compares.
            let depth = if k % 4 == 0 { Depth::Thorough } else { Depth::Quick };
            let outcome = exercise(&case, Some(&original), &work.join("out"), pdfium().as_deref(), depth);
            calls += outcome.calls;
            succeeded += outcome.succeeded;
            for f in outcome.failures {
                failures.push(format!("{name} seed {seed} ({}): {f}", if k % 2 == 0 { "decompressed" } else { "as is" }));
            }
            cases += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    // Most damaged files still open: the cases reach past the first error.
    assert!(succeeded * 2 > calls, "only {succeeded} of {calls} calls returned a result");
    assert!(failures.is_empty(), "{} of {cases} cases panicked:\n{}", failures.len(), failures.join("\n"));
}
