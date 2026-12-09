//! Fuzzing: damages PDFs over and over and runs the library on each copy.
//!
//!     cargo run --release -p pdf2word-core --example fuzz -- [--seconds 600]
//!         [--thorough] [--seed N] [--out DIR] [file.pdf…]
//!
//! Without files it uses the test fixtures. Each case runs in a child process
//! (this program with `--one`), so a crash, an abort (stack overflow) or a
//! hang (over `--timeout` seconds) is caught as well as a panic. Failing
//! cases are kept in `DIR/failures` with what happened; `--one FILE` replays
//! one. Cases are made from the seed, so a run can be repeated.

use pdf2word_core::robustness::{decompressed, exercise, mutate, Depth, Rng};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut seconds, mut seed, mut timeout, mut thorough) = (600u64, 1u64, 120u64, false);
    let mut out = PathBuf::from("target/fuzz");
    let (mut files, mut one, mut original) = (Vec::new(), None, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--seconds" => seconds = args.next().and_then(|v| v.parse().ok()).expect("--seconds N"),
            "--seed" => seed = args.next().and_then(|v| v.parse().ok()).expect("--seed N"),
            "--timeout" => timeout = args.next().and_then(|v| v.parse().ok()).expect("--timeout N"),
            "--thorough" => thorough = true,
            "--out" => out = args.next().map(PathBuf::from).expect("--out DIR"),
            "--one" => one = args.next().map(PathBuf::from),
            "--original" => original = args.next().map(PathBuf::from),
            "-h" | "--help" => {
                println!("fuzz [--seconds N] [--thorough] [--seed N] [--timeout N] [--out DIR] [file.pdf…] | --one FILE [--original FILE]");
                return;
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    let depth = if thorough { Depth::Thorough } else { Depth::Quick };
    let pdfium = std::env::var_os("PDFIUM_DYNAMIC_LIB_PATH").map(PathBuf::from);

    // A child: run one case and report its panics.
    if let Some(case) = one {
        std::panic::set_hook(Box::new(|_| {}));
        let work = case.with_extension("work");
        let outcome = exercise(&case, original.as_deref(), &work, pdfium.as_deref(), depth);
        let _ = std::fs::remove_dir_all(&work);
        println!("ok {} of {}", outcome.succeeded, outcome.calls);
        for f in &outcome.failures {
            println!("{f}");
        }
        std::process::exit(if outcome.failures.is_empty() { 0 } else { 3 });
    }

    if files.is_empty() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        files = std::fs::read_dir(&fixtures).expect("fixtures").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "pdf")).collect();
        files.sort();
    }
    let seeds: Vec<(PathBuf, Vec<u8>, Option<Vec<u8>>)> = files
        .iter()
        .map(|f| {
            let raw = std::fs::read(f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            let plain = decompressed(&raw);
            (f.clone(), raw, plain)
        })
        .collect();
    let failures_dir = out.join("failures");
    std::fs::create_dir_all(&failures_dir).expect("output folder");
    let me = std::env::current_exe().expect("this program");
    let end = Instant::now() + Duration::from_secs(seconds);
    let (mut cases, mut failed) = (0u64, 0u64);
    // How deep the cases get: calls that returned a result, of all calls.
    let (mut calls, mut succeeded) = (0usize, 0usize);
    while Instant::now() < end {
        let n = seed + cases;
        let (file, raw, plain) = &seeds[(cases as usize) % seeds.len()];
        let mut rng = Rng::new(n);
        // Half the cases damage the decompressed copy, whose content
        // streams are text, half the file as it is.
        let base = if n % 2 == 0 { plain.as_ref().unwrap_or(raw) } else { raw };
        let bytes = mutate(base, &mut rng);
        let case = out.join("case.pdf");
        std::fs::write(&case, &bytes).expect("writing a case");
        let mut cmd = Command::new(&me);
        cmd.arg("--one").arg(&case).arg("--original").arg(file).stdout(Stdio::piped()).stderr(Stdio::null());
        if thorough {
            cmd.arg("--thorough");
        }
        let mut child = cmd.spawn().expect("starting a case");
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if started.elapsed() > Duration::from_secs(timeout) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break None,
            }
        };
        let mut report = String::new();
        if let Some(mut o) = child.stdout.take() {
            use std::io::Read;
            let _ = o.read_to_string(&mut report);
        }
        let mut lines = report.lines();
        if let Some((ok, of)) = lines.next().and_then(|l| l.strip_prefix("ok ")).and_then(|l| l.split_once(" of ")) {
            succeeded += ok.parse::<usize>().unwrap_or(0);
            calls += of.parse::<usize>().unwrap_or(0);
        }
        let report = lines.collect::<Vec<_>>().join("\n");
        let what = match status {
            Some(s) if s.success() => None,
            Some(s) if s.code() == Some(3) => Some(report.trim().to_string()),
            Some(s) => Some(format!("crashed ({s}) {}", report.trim())),
            None => Some(format!("took over {timeout} s")),
        };
        if let Some(what) = what {
            failed += 1;
            let name = format!("{}-{n}", file.file_stem().unwrap_or_default().to_string_lossy());
            let _ = std::fs::write(failures_dir.join(format!("{name}.pdf")), &bytes);
            let _ = std::fs::write(failures_dir.join(format!("{name}.txt")), format!("{}\nseed {n}\n{what}\n", file.display()));
            println!("FAIL {name}: {}", what.lines().next().unwrap_or(""));
        }
        cases += 1;
        if cases % 50 == 0 {
            println!("{cases} cases, {failed} failed; {}% of calls returned a result", succeeded * 100 / calls.max(1));
        }
    }
    println!("{cases} cases, {failed} failed; {}% of calls returned a result{}", succeeded * 100 / calls.max(1), if failed > 0 { format!(" (see {})", failures_dir.display()) } else { String::new() });
    if failed > 0 {
        std::process::exit(1);
    }
}
