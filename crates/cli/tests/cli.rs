//! The command line as a script sees it: a watched folder converted once,
//! with a JSON line per file. Needs the PDFium library; when it cannot be
//! found the test is skipped.

use std::path::Path;
use std::process::Command;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures").join(name)
}

#[test]
fn watch_once_prints_a_json_line_per_file() {
    if let Err(e) = pdf2word_core::load_pdfium(None) {
        eprintln!("skipping: {e}");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdf2word-cli-watch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let inbox = dir.join("inbox");
    let out = dir.join("out");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::copy(fixture("report.pdf"), inbox.join("report.pdf")).unwrap();
    // Not a PDF, and a hidden file: both left alone.
    std::fs::write(inbox.join("notes.txt"), "hello").unwrap();
    std::fs::copy(fixture("report.pdf"), inbox.join(".partial.pdf")).unwrap();

    let run = || {
        Command::new(env!("CARGO_BIN_EXE_pdf2word"))
            .arg("--watch")
            .arg(&inbox)
            .args(["--once", "--json", "--interval", "0.2", "--ocr", "never", "-f", "md", "-o"])
            .arg(&out)
            .output()
            .unwrap()
    };
    let first = run();
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    let stdout = String::from_utf8(first.stdout).unwrap();
    let lines: Vec<serde_json::Value> = stdout.lines().map(|l| serde_json::from_str(l).expect(l)).collect();
    assert_eq!(lines.len(), 1, "{stdout}");
    let r = &lines[0];
    assert_eq!(r["ok"], true);
    assert_eq!(r["format"], "md");
    assert_eq!(r["pages"], 2);
    assert!(r["tables"].as_u64().unwrap() >= 1);
    assert!(r["input"].as_str().unwrap().ends_with("report.pdf"));
    let md = Path::new(r["output"].as_str().unwrap());
    assert_eq!(md, out.join("report.md"));
    assert!(std::fs::read_to_string(md).unwrap().contains("Quarterly"));

    // Its output is newer now, so a second run has nothing to do.
    let second = run();
    assert!(second.status.success());
    assert!(second.stdout.is_empty(), "{}", String::from_utf8_lossy(&second.stdout));
    let _ = std::fs::remove_dir_all(&dir);
}
