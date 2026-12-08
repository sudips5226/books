//! Undo history of an edited PDF, kept small on disk.
//!
//! Edits are written as incremental updates: each version is the version
//! before it with some bytes appended. A version is therefore stored as just
//! those bytes (a delta); only a version that rewrote the file (compacting)
//! is stored whole. One file holds the current version, rebuilt from the
//! original and the deltas on undo and redo.

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};

/// A stored version.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rev {
    id: u64,
    /// Length of the whole version.
    len: u64,
    /// Bytes appended to the version before it, or (`whole`) the version itself.
    file: PathBuf,
    whole: bool,
    /// What the edit was ("Replacing text" …), and when (seconds since 1970).
    label: String,
    time: u64,
}

/// One version in the history, for showing it ([`History::steps`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// What the edit was.
    pub label: String,
    /// When it was made (seconds since 1970; 0 when not known).
    pub time: u64,
    /// Applied (else undone, and can be redone).
    pub done: bool,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The versions of one PDF. (A clone describes the same files: change
/// only one of them.)
#[derive(Clone, Debug)]
pub struct History {
    dir: PathBuf,
    base: PathBuf,
    /// Applied versions, oldest first (the last is current).
    done: Vec<Rev>,
    /// Undone versions, the next to redo last.
    undone: Vec<Rev>,
    /// The current version as a PDF (`None`: the original).
    current: Option<PathBuf>,
    next_id: u64,
}

/// Whether file `a` is the start of file `b`.
fn is_prefix(a: &Path, b: &Path) -> anyhow::Result<bool> {
    let (la, lb) = (std::fs::metadata(a)?.len(), std::fs::metadata(b)?.len());
    if la > lb {
        return Ok(false);
    }
    let mut ra = BufReader::with_capacity(1 << 16, File::open(a)?);
    let mut rb = BufReader::with_capacity(1 << 16, File::open(b)?);
    let (mut ba, mut bb) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    let mut left = la;
    while left > 0 {
        let n = (left as usize).min(ba.len());
        ra.read_exact(&mut ba[..n])?;
        rb.read_exact(&mut bb[..n])?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

/// Copies bytes `from..` of `src` to the end of `out`.
fn append_from(src: &Path, from: u64, out: &mut File) -> anyhow::Result<()> {
    let mut f = File::open(src)?;
    std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(from))?;
    std::io::copy(&mut f, out)?;
    Ok(())
}

impl History {
    /// An empty history for `base` (the original PDF), stored in `dir`.
    pub fn new(base: &Path, dir: &Path) -> History {
        History { dir: dir.to_path_buf(), base: base.to_path_buf(), done: Vec::new(), undone: Vec::new(), current: None, next_id: 1 }
    }

    /// The history saved in `dir` by [`History::save`], if its files are all there.
    pub fn load(base: &Path, dir: &Path) -> Option<History> {
        let text = std::fs::read_to_string(dir.join("history.txt")).ok()?;
        let mut h = History::new(base, dir);
        for line in text.lines() {
            // kind, id, length, delta/whole, file[, time, label]
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() != 5 && f.len() != 7 {
                continue;
            }
            let (time, label) = if f.len() == 7 { (f[5].parse().unwrap_or(0), f[6].to_string()) } else { (0, String::new()) };
            let rev = Rev { id: f[1].parse().ok()?, len: f[2].parse().ok()?, whole: f[3] == "whole", file: dir.join(f[4]), label, time };
            if !rev.file.is_file() {
                return None;
            }
            h.next_id = h.next_id.max(rev.id + 1);
            match f[0] {
                "done" => h.done.push(rev),
                "undone" => h.undone.push(rev),
                _ => {}
            }
        }
        if h.done.is_empty() && h.undone.is_empty() {
            return None;
        }
        h.current = h.done.last().and_then(|r| {
            let p = dir.join(format!("current-{}.pdf", r.id));
            (p.is_file() && std::fs::metadata(&p).is_ok_and(|m| m.len() == r.len)).then_some(p)
        });
        if h.current.is_none() && !h.done.is_empty() {
            h.rebuild().ok()?;
        }
        Some(h)
    }

    /// Writes the list of versions (so that [`History::load`] finds them again).
    pub fn save(&self) -> anyhow::Result<()> {
        if self.done.is_empty() && self.undone.is_empty() {
            let _ = std::fs::remove_file(self.dir.join("history.txt"));
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let mut s = String::new();
        for (kind, list) in [("done", &self.done), ("undone", &self.undone)] {
            for r in list {
                let name = r.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let label: String = r.label.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                s.push_str(&format!("{kind}\t{}\t{}\t{}\t{name}\t{}\t{label}\n", r.id, r.len, if r.whole { "whole" } else { "delta" }, r.time));
            }
        }
        std::fs::write(self.dir.join("history.txt"), s)?;
        Ok(())
    }

    /// The PDF as it is now.
    pub fn current(&self) -> PathBuf {
        self.current.clone().unwrap_or_else(|| self.base.clone())
    }

    /// Number of versions that can be undone.
    pub fn undo_count(&self) -> usize {
        self.done.len()
    }

    pub fn redo_count(&self) -> usize {
        self.undone.len()
    }

    /// Bytes the history takes on disk (deltas, whole versions and the current file).
    pub fn disk_usage(&self) -> u64 {
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        self.done.iter().chain(&self.undone).map(|r| size(&r.file)).sum::<u64>() + self.current.as_deref().map(size).unwrap_or(0)
    }

    /// Makes `pdf` (an edit of the current version) the current version; the
    /// file is moved into the history. Undone versions are dropped.
    pub fn commit(&mut self, pdf: &Path) -> anyhow::Result<PathBuf> {
        self.commit_labelled(pdf, "")
    }

    /// Like [`History::commit`], saying what the edit was (for [`History::steps`]).
    pub fn commit_labelled(&mut self, pdf: &Path, label: &str) -> anyhow::Result<PathBuf> {
        std::fs::create_dir_all(&self.dir).with_context(|| format!("cannot create {}", self.dir.display()))?;
        let prev = self.current();
        let len = std::fs::metadata(pdf)?.len();
        let id = self.next_id;
        self.next_id += 1;
        let rev = if is_prefix(&prev, pdf)? {
            let file = self.dir.join(format!("r{id}.delta"));
            let mut out = File::create(&file)?;
            append_from(pdf, std::fs::metadata(&prev)?.len(), &mut out)?;
            out.flush()?;
            Rev { id, len, file, whole: false, label: label.to_string(), time: now() }
        } else {
            let file = self.dir.join(format!("r{id}.pdf"));
            std::fs::copy(pdf, &file)?;
            Rev { id, len, file, whole: true, label: label.to_string(), time: now() }
        };
        for r in self.undone.drain(..) {
            let _ = std::fs::remove_file(&r.file);
        }
        self.done.push(rev);
        let target = self.dir.join(format!("current-{id}.pdf"));
        if std::fs::rename(pdf, &target).is_err() {
            std::fs::copy(pdf, &target)?;
            let _ = std::fs::remove_file(pdf);
        }
        self.set_current(Some(target));
        self.save()?;
        Ok(self.current())
    }

    /// Goes back one version; returns the PDF as it is then.
    pub fn undo(&mut self) -> anyhow::Result<Option<PathBuf>> {
        let Some(r) = self.done.pop() else { return Ok(None) };
        self.undone.push(r);
        if let Err(e) = self.rebuild() {
            let r = self.undone.pop().unwrap();
            self.done.push(r);
            return Err(e);
        }
        self.save()?;
        Ok(Some(self.current()))
    }

    /// Applies the last undone version again.
    pub fn redo(&mut self) -> anyhow::Result<Option<PathBuf>> {
        let Some(r) = self.undone.pop() else { return Ok(None) };
        self.done.push(r);
        if let Err(e) = self.rebuild() {
            let r = self.done.pop().unwrap();
            self.undone.push(r);
            return Err(e);
        }
        self.save()?;
        Ok(Some(self.current()))
    }

    /// The versions, oldest first: the applied ones, then the undone ones in
    /// the order they would be redone.
    pub fn steps(&self) -> Vec<Step> {
        let step = |r: &Rev, done| Step { label: r.label.clone(), time: r.time, done };
        self.done.iter().map(|r| step(r, true)).chain(self.undone.iter().rev().map(|r| step(r, false))).collect()
    }

    /// Goes to the version with `applied` edits applied (0: the original),
    /// undoing or redoing as many as it takes, in one step. Returns the PDF
    /// as it is then.
    pub fn go_to(&mut self, applied: usize) -> anyhow::Result<PathBuf> {
        let total = self.done.len() + self.undone.len();
        if applied > total {
            bail!("there are only {total} versions");
        }
        if applied == self.done.len() {
            return Ok(self.current());
        }
        let (done, undone) = (self.done.clone(), self.undone.clone());
        while self.done.len() > applied {
            let r = self.done.pop().unwrap();
            self.undone.push(r);
        }
        while self.done.len() < applied {
            let r = self.undone.pop().unwrap();
            self.done.push(r);
        }
        if let Err(e) = self.rebuild() {
            (self.done, self.undone) = (done, undone);
            return Err(e);
        }
        self.save()?;
        Ok(self.current())
    }

    /// Removes every version and its files.
    pub fn clear(&mut self) {
        for r in self.done.drain(..).chain(self.undone.drain(..)) {
            let _ = std::fs::remove_file(&r.file);
        }
        self.set_current(None);
        let _ = std::fs::remove_file(self.dir.join("history.txt"));
    }

    fn set_current(&mut self, p: Option<PathBuf>) {
        if let Some(old) = self.current.take() {
            if Some(&old) != p.as_ref() {
                let _ = std::fs::remove_file(old);
            }
        }
        self.current = p;
    }

    /// Writes the current version (the last applied one) from the original,
    /// the last whole version before it and the deltas after that.
    fn rebuild(&mut self) -> anyhow::Result<()> {
        let Some(last) = self.done.last().cloned() else {
            self.set_current(None);
            return Ok(());
        };
        let start = self.done.iter().rposition(|r| r.whole);
        let target = self.dir.join(format!("current-{}.pdf", last.id));
        let tmp = self.dir.join(format!("current-{}.tmp", last.id));
        {
            let mut out = File::create(&tmp)?;
            let first = match start {
                Some(k) => {
                    append_from(&self.done[k].file, 0, &mut out)?;
                    k + 1
                }
                None => {
                    append_from(&self.base, 0, &mut out)?;
                    0
                }
            };
            for r in &self.done[first..] {
                append_from(&r.file, 0, &mut out)?;
            }
            out.flush()?;
        }
        let len = std::fs::metadata(&tmp)?.len();
        if len != last.len {
            let _ = std::fs::remove_file(&tmp);
            bail!("the edit history is damaged (version {} should be {} bytes, not {len})", last.id, last.len);
        }
        if self.current.as_ref() == Some(&target) {
            self.current = None;
        }
        std::fs::rename(&tmp, &target).map_err(|e| anyhow!("cannot write {}: {e}", target.display()))?;
        self.set_current(Some(target));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pdf2word-history-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn deltas_undo_redo_and_reload() {
        let d = dir("basic");
        let base = d.join("in.pdf");
        std::fs::write(&base, vec![b'a'; 100_000]).unwrap();
        let hist = d.join("hist");
        let mut h = History::new(&base, &hist);
        let mut contents = vec![std::fs::read(&base).unwrap()];
        // Three incremental edits and a rewrite.
        for (i, extra) in [&b"one"[..], b"two", b"three"].iter().enumerate() {
            let mut next = contents.last().unwrap().clone();
            next.extend_from_slice(extra);
            let p = d.join(format!("edit{i}.pdf"));
            std::fs::write(&p, &next).unwrap();
            let cur = h.commit(&p).unwrap();
            assert_eq!(std::fs::read(&cur).unwrap(), next);
            assert!(!p.exists());
            contents.push(next);
        }
        let rewritten = b"rewritten".to_vec();
        let p = d.join("compact.pdf");
        std::fs::write(&p, &rewritten).unwrap();
        h.commit(&p).unwrap();
        contents.push(rewritten);
        // Only one full copy of the 100 kB file: the current one.
        assert!(h.disk_usage() < 100_000 + 100, "{}", h.disk_usage());
        for k in (0..4).rev() {
            let cur = h.undo().unwrap().unwrap();
            assert_eq!(std::fs::read(&cur).unwrap(), contents[k], "undo to {k}");
        }
        assert_eq!(h.current(), base);
        assert!(h.undo().unwrap().is_none());
        for k in 1..=2 {
            let cur = h.redo().unwrap().unwrap();
            assert_eq!(std::fs::read(&cur).unwrap(), contents[k], "redo to {k}");
        }
        assert_eq!((h.undo_count(), h.redo_count()), (2, 2));
        // Saved and found again.
        let again = History::load(&base, &hist).unwrap();
        assert_eq!((again.undo_count(), again.redo_count()), (2, 2));
        assert_eq!(std::fs::read(again.current()).unwrap(), contents[2]);
        let mut again = again;
        assert_eq!(std::fs::read(again.redo().unwrap().unwrap()).unwrap(), contents[3]);
        assert_eq!(std::fs::read(again.redo().unwrap().unwrap()).unwrap(), contents[4]);
        // A new edit drops what was undone.
        again.undo().unwrap();
        let p = d.join("other.pdf");
        let mut other = contents[3].clone();
        other.extend_from_slice(b"other");
        std::fs::write(&p, &other).unwrap();
        again.commit(&p).unwrap();
        assert_eq!(again.redo_count(), 0);
        again.clear();
        assert_eq!(again.current(), base);

        // Labelled steps, and jumps to any of them.
        let mut h = History::new(&base, &d.join("steps"));
        let mut versions = vec![std::fs::read(&base).unwrap()];
        for (i, label) in ["Bold", "Delete", "Insert"].iter().enumerate() {
            let mut next = versions.last().unwrap().clone();
            next.extend_from_slice(label.as_bytes());
            let p = d.join(format!("s{i}.pdf"));
            std::fs::write(&p, &next).unwrap();
            h.commit_labelled(&p, label).unwrap();
            versions.push(next);
        }
        let cur = h.go_to(1).unwrap();
        assert_eq!(std::fs::read(&cur).unwrap(), versions[1]);
        let labels: Vec<(String, bool)> = h.steps().into_iter().map(|s| (s.label, s.done)).collect();
        assert_eq!(labels, vec![("Bold".into(), true), ("Delete".into(), false), ("Insert".into(), false)]);
        assert_eq!(std::fs::read(h.go_to(3).unwrap()).unwrap(), versions[3]);
        assert_eq!(h.go_to(0).unwrap(), base);
        assert!(h.go_to(4).is_err());
        // Labels and times are kept on disk.
        let again = History::load(&base, &d.join("steps")).unwrap();
        assert_eq!(again.steps().iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["Bold", "Delete", "Insert"]);
        assert!(again.steps()[0].time > 0);
        assert!(std::fs::read_dir(&hist).unwrap().next().is_none(), "files left behind");
    }

    #[test]
    fn damaged_history_is_reported() {
        let d = dir("damaged");
        let base = d.join("in.pdf");
        std::fs::write(&base, b"base").unwrap();
        let mut h = History::new(&base, &d.join("h"));
        let p = d.join("e.pdf");
        std::fs::write(&p, b"base+1").unwrap();
        h.commit(&p).unwrap();
        let p = d.join("e2.pdf");
        std::fs::write(&p, b"base+1+2").unwrap();
        h.commit(&p).unwrap();
        // The original changed under the history.
        std::fs::write(&base, b"BASE!").unwrap();
        assert!(h.undo().is_err());
        assert_eq!(h.undo_count(), 2, "nothing changes when the version cannot be built");
    }
}
