//! Batch work: a folder watched for PDFs to convert.
//!
//! [`Watcher::poll`] lists the folder and returns the PDFs that are ready:
//! new or changed since they were last converted, and no longer being
//! written (the same size and time at two looks in a row). It only looks;
//! the caller converts each file and then calls [`Watcher::done`]. On the
//! first look, files whose output exists and is newer are taken as done.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::export::OutputFormat;

/// What a file looked like: its size and time of change.
type Stamp = (u64, Option<SystemTime>);

pub struct Watcher {
    dir: PathBuf,
    out_dir: Option<PathBuf>,
    format: OutputFormat,
    /// Files seen once, not yet ready (they may still be growing).
    seen: HashMap<PathBuf, Stamp>,
    /// Files converted (or that failed), as they were then.
    done: HashMap<PathBuf, Stamp>,
    first: bool,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    m.is_file().then(|| (m.len(), m.modified().ok()))
}

/// Whether a file name is one to convert: a PDF, not hidden, not a
/// temporary or partial file.
fn wanted(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let is_pdf = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    is_pdf && !name.starts_with('.') && !name.starts_with("~$") && !name.starts_with('~')
}

impl Watcher {
    /// Watches `dir`; outputs go into `out_dir` (next to each PDF when None)
    /// in `format`.
    pub fn new(dir: &Path, out_dir: Option<&Path>, format: OutputFormat) -> Self {
        Watcher { dir: dir.to_path_buf(), out_dir: out_dir.map(Path::to_path_buf), format, seen: HashMap::new(), done: HashMap::new(), first: true }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the output of a PDF of the folder goes.
    pub fn output_for(&self, input: &Path) -> PathBuf {
        let name = input.file_stem().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("document")).with_extension(self.format.extension());
        match &self.out_dir {
            Some(d) => d.join(name),
            None => input.with_file_name(name),
        }
    }

    /// The PDFs ready to convert, in name order.
    pub fn poll(&mut self) -> anyhow::Result<Vec<PathBuf>> {
        let first = std::mem::replace(&mut self.first, false);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.dir)
            .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", self.dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| wanted(p))
            .collect();
        files.sort();
        // Files that went away are forgotten (one put back is new again).
        self.seen.retain(|p, _| files.contains(p));
        self.done.retain(|p, _| files.contains(p));
        let mut ready = Vec::new();
        for path in files {
            let Some(now) = stamp(&path) else { continue };
            if self.done.get(&path) == Some(&now) {
                continue;
            }
            if first && !self.done.contains_key(&path) {
                // Already converted before the watch began?
                let out = self.output_for(&path);
                let newer = match (std::fs::metadata(&out).and_then(|m| m.modified()).ok(), now.1) {
                    (Some(o), Some(i)) => o >= i,
                    _ => false,
                };
                if newer {
                    self.done.insert(path, now);
                    continue;
                }
            }
            if now.0 > 0 && self.seen.get(&path) == Some(&now) {
                self.seen.remove(&path);
                ready.push(path);
            } else {
                self.seen.insert(path, now);
            }
        }
        Ok(ready)
    }

    /// Records a file as converted (or failed: it is tried again only once
    /// it changes).
    pub fn done(&mut self, path: &Path) {
        if let Some(s) = stamp(path) {
            self.done.insert(path.to_path_buf(), s);
        }
        self.seen.remove(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_ready_once_they_stop_changing() {
        let dir = std::env::temp_dir().join(format!("pdf2word-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.pdf");
        let b = dir.join("b.PDF");
        std::fs::write(&a, b"%PDF-1.4 a").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join(".hidden.pdf"), b"x").unwrap();
        std::fs::write(dir.join("~$lock.pdf"), b"x").unwrap();
        // b.PDF was converted before the watch began: its output is newer.
        std::fs::write(&b, b"%PDF-1.4 b").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&b).unwrap().set_modified(old).unwrap();
        std::fs::write(dir.join("b.docx"), b"done").unwrap();

        let mut w = Watcher::new(&dir, None, OutputFormat::Docx);
        assert_eq!(w.output_for(&a), dir.join("a.docx"));
        // Seen once: it may still be growing.
        assert!(w.poll().unwrap().is_empty());
        // Unchanged at the second look: ready; then done.
        assert_eq!(w.poll().unwrap(), vec![a.clone()]);
        w.done(&a);
        assert!(w.poll().unwrap().is_empty());
        // Changed: ready again after it settles.
        std::fs::write(&a, b"%PDF-1.4 a, longer").unwrap();
        assert!(w.poll().unwrap().is_empty());
        assert_eq!(w.poll().unwrap(), vec![a.clone()]);
        w.done(&a);
        // A file that keeps growing waits.
        let c = dir.join("c.pdf");
        std::fs::write(&c, b"%PDF").unwrap();
        assert!(w.poll().unwrap().is_empty());
        std::fs::write(&c, b"%PDF-1.4 more").unwrap();
        assert!(w.poll().unwrap().is_empty());
        assert_eq!(w.poll().unwrap(), vec![c.clone()]);
        // Outputs into another folder, in another format.
        let w = Watcher::new(&dir, Some(&dir.join("out")), OutputFormat::Markdown);
        assert_eq!(w.output_for(&b), dir.join("out").join("b.md"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
