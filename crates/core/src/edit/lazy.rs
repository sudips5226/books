//! Reading a PDF's objects when they are needed instead of all at once.
//!
//! lopdf reads a whole file into memory as Rust objects before anything can
//! be done with it: a 55 MB book of 1,170 pages becomes about 150 MB, and an
//! edit held several such copies. Here the cross-reference table is read once
//! (by lopdf, so offsets, trailer and object numbers are exactly lopdf's) and
//! objects are then read from the file when they are reached, by the same
//! rules as lopdf's parser, so they compare equal to what lopdf would load.
//!
//! A [`Partial`] document holds the catalog and what it reaches, the page
//! tree with every page dictionary, and the contents, resources and
//! annotations of only the pages asked for; more pages are added on demand.
//! Files lopdf has to repair, encrypted files and files opened with a
//! password are not read this way: callers then load them whole.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

/// lopdf's limits on nesting (arrays, dictionaries) and on nested parentheses in strings.
const MAX_NESTING_DEPTH: usize = 100;
const MAX_BRACKET: usize = 100;

/// Bytes read at once when an object is asked for: the objects of a page
/// are usually near each other, so the next one is often in what was read.
const READ_AHEAD: usize = 64 * 1024;
/// Object streams kept decompressed by a reader at most.
const CONTAINERS_KEPT: usize = 64;

/// Set to load every PDF whole, as before (a way out should the on-demand
/// reading ever differ from lopdf).
const FULL_LOAD_ENV: &str = "PDF2WORD_FULL_LOAD";

/// The cross-reference table of a file, to read its objects from.
pub(crate) struct Index {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
    /// Where `%PDF-` starts: lopdf's offsets count from there.
    header: usize,
    /// lopdf's reading of the file with every object left out: trailer,
    /// cross-reference table, highest object number, version.
    skeleton: Document,
    /// Offsets of the objects, sorted: an object ends where the next begins.
    offsets: Vec<usize>,
    /// What [`Self::objects_containing`] found, by marker (the file does not change).
    found: std::sync::Mutex<HashMap<Vec<u8>, Vec<ObjectId>>>,
}

/// The numbers objects carry where the table says they are, as lopdf found
/// them while making an [`Index`] (it files an object under the number it
/// carries, which a damaged file may not agree with the table on).
static FOUND: std::sync::Mutex<Vec<ObjectId>> = std::sync::Mutex::new(Vec::new());
/// One index is made at a time (they share [`FOUND`]).
static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn drop_all(id: ObjectId, _: &mut Object) -> Option<(ObjectId, Object)> {
    FOUND.lock().unwrap_or_else(|e| e.into_inner()).push(id);
    None
}

impl Index {
    /// The index of `path`, or `None` when the file is to be loaded whole.
    pub(crate) fn open(path: &Path, password: Option<&str>) -> Option<Index> {
        if password.is_some_and(|p| !p.is_empty()) || std::env::var_os(FULL_LOAD_ENV).is_some() {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let bytes = std::fs::read(path).ok()?;
        if bytes.len() as u64 != meta.len() {
            return None;
        }
        // Encrypted files are decrypted by lopdf as a whole.
        let tail = &bytes[bytes.len().saturating_sub(1 << 16)..];
        if tail.windows(8).any(|w| w == b"/Encrypt") {
            return None;
        }
        let header = bytes.windows(5).position(|w| w == b"%PDF-").unwrap_or(0);
        let options = lopdf::LoadOptions { filter: Some(drop_all), ..Default::default() };
        let (skeleton, found) = {
            let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
            FOUND.lock().unwrap_or_else(|e| e.into_inner()).clear();
            let skeleton = Document::load_mem_with_options(&bytes, options);
            (skeleton, std::mem::take(&mut *FOUND.lock().unwrap_or_else(|e| e.into_inner())))
        };
        let skeleton = skeleton.ok()?;
        drop(bytes);
        // Every object where the table puts it, carrying its own number, and
        // read by lopdf: otherwise lopdf's result is not what reading by the
        // table gives.
        let mut expected: Vec<ObjectId> = skeleton
            .reference_table
            .entries
            .iter()
            .filter_map(|(n, e)| match e {
                XrefEntry::Normal { generation, .. } => Some((*n, *generation)),
                _ => None,
            })
            .collect();
        let mut found = found;
        expected.sort_unstable();
        found.sort_unstable();
        if found != expected {
            return None;
        }
        // A repaired table, or anything that came out unlike a plain read: whole.
        if skeleton.xref_recovery.is_some() || skeleton.encryption_state.is_some() || skeleton.trailer.has(b"Encrypt") || !skeleton.objects.is_empty() {
            return None;
        }
        let mut offsets: Vec<usize> = skeleton
            .reference_table
            .entries
            .values()
            .filter_map(|e| match e {
                XrefEntry::Normal { offset, .. } => Some(*offset as usize),
                _ => None,
            })
            .collect();
        offsets.sort_unstable();
        offsets.dedup();
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let index = Index { path, len: meta.len(), modified, header, skeleton, offsets, found: Default::default() };
        // lopdf rebuilds the table of a file whose page tree it cannot reach.
        index.page_tree_reached().then_some(index)
    }

    /// Whether the catalog leads to the root of a page tree with `/Kids`
    /// (lopdf's test for a table to be rebuilt).
    fn page_tree_reached(&self) -> bool {
        let Some(mut reader) = self.reader() else { return false };
        let deref = |o: Object, reader: &mut Reader| match o {
            Object::Reference(id) => reader.get(id),
            o => Some(o),
        };
        let Some(catalog) = self.skeleton.trailer.get(b"Root").ok().and_then(|r| r.as_reference().ok()).and_then(|r| reader.get(r)) else { return false };
        let Some(Ok(root)) = catalog.as_dict().ok().and_then(|c| c.get(b"Pages").ok()).map(|p| p.as_reference()) else { return false };
        let Some(Object::Dictionary(root)) = reader.get(root) else { return false };
        let Some(kids) = root.get(b"Kids").ok().cloned() else { return false };
        // `get_deref` follows references as far as they go.
        let mut kids = Some(kids);
        for _ in 0..32 {
            match kids {
                Some(Object::Array(_)) => return true,
                Some(o @ Object::Reference(_)) => kids = deref(o, &mut reader),
                _ => return false,
            }
        }
        false
    }

    /// Whether `path` is still the file this index was made from.
    pub(crate) fn describes(&self, path: &Path) -> bool {
        let same_path = path.canonicalize().map(|p| p == self.path).unwrap_or(false);
        same_path && std::fs::metadata(path).is_ok_and(|m| m.len() == self.len && m.modified().ok() == Some(self.modified))
    }

    /// A reader of the file's objects (`None` if the file changed).
    pub(crate) fn reader(&self) -> Option<Reader<'_>> {
        let file = File::open(&self.path).ok()?;
        let meta = file.metadata().ok()?;
        (meta.len() == self.len && meta.modified().ok() == Some(self.modified)).then(|| self.resume(ReadState { file, containers: HashMap::new(), window_start: 0, window: Vec::new(), head: None }))
    }

    /// A reader going on from where another left off (what it has read is kept).
    fn resume(&self, state: ReadState) -> Reader<'_> {
        Reader { index: self, state }
    }

    /// The objects whose bytes in the file contain `marker`, and every object
    /// kept in an object stream (compressed, so not seen in the bytes).
    fn objects_containing(&self, reader: &mut Reader, marker: &[u8]) -> Vec<ObjectId> {
        if let Some(ids) = self.found.lock().unwrap_or_else(|e| e.into_inner()).get(marker) {
            return ids.clone();
        }
        // Where each object starts, by offset.
        let mut starts: Vec<(usize, ObjectId)> = Vec::new();
        let mut out = Vec::new();
        for (n, e) in self.skeleton.reference_table.entries.iter() {
            match e {
                XrefEntry::Normal { offset, generation } => starts.push((*offset as usize, (*n, *generation))),
                XrefEntry::Compressed { .. } => out.push((*n, 0)),
                _ => {}
            }
        }
        starts.sort_unstable();
        let chunk = 1 << 20;
        let mut at = 0;
        while at < self.body_len() && !marker.is_empty() {
            let end = (at + chunk + marker.len() - 1).min(self.body_len());
            let Some(bytes) = reader.read(at, end) else { break };
            for i in memchr::memmem::find_iter(&bytes, marker) {
                let pos = at + i;
                let k = starts.partition_point(|&(o, _)| o <= pos);
                if k > 0 {
                    out.push(starts[k - 1].1);
                }
            }
            at += chunk;
        }
        out.sort_unstable();
        out.dedup();
        self.found.lock().unwrap_or_else(|e| e.into_inner()).insert(marker.to_vec(), out.clone());
        out
    }

    /// Length of the file from `%PDF-` on, as lopdf sees it.
    fn body_len(&self) -> usize {
        self.len as usize - self.header
    }

    /// Where the object at `offset` ends at the latest (lopdf's bound for
    /// finding a stream's end when its length is wrong).
    fn object_end(&self, offset: usize) -> usize {
        let next = self.offsets.get(self.offsets.partition_point(|&o| o <= offset)).copied();
        let xref = (self.skeleton.xref_start > offset).then_some(self.skeleton.xref_start);
        next.into_iter().chain(xref).min().unwrap_or(self.body_len()).min(self.body_len())
    }

    /// Every object number in the file.
    fn object_numbers(&self) -> Vec<u32> {
        self.skeleton.reference_table.entries.iter().filter(|(_, e)| matches!(e, XrefEntry::Normal { .. } | XrefEntry::Compressed { .. })).map(|(n, _)| *n).collect()
    }
}

/// Reads objects of an [`Index`]'s file.
pub(crate) struct Reader<'a> {
    index: &'a Index,
    state: ReadState,
}

/// What a [`Reader`] has open and has read, kept from one read to the next.
pub(crate) struct ReadState {
    file: File,
    /// Object streams read so far, by object number.
    containers: HashMap<u32, Option<Arc<BTreeMap<ObjectId, Object>>>>,
    /// The bytes last read ahead, and where they start.
    window_start: usize,
    window: Vec<u8>,
    /// The dictionary of the stream last met when only dictionaries were read.
    head: Option<(ObjectId, Dictionary)>,
}

fn read_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::FileExt::seek_read(file, buf, offset)
    }
}

impl Reader<'_> {
    /// Bytes `start..end` (offsets as lopdf counts them). A short range is
    /// read with what follows it, for the next objects.
    fn bytes(&mut self, start: usize, end: usize) -> Option<Vec<u8>> {
        let end = end.min(self.index.body_len());
        if start > end {
            return None;
        }
        let st = &self.state;
        if start >= st.window_start && end <= st.window_start + st.window.len() {
            return Some(st.window[start - st.window_start..end - st.window_start].to_vec());
        }
        if end - start <= READ_AHEAD / 4 {
            let window = self.read(start, (start + READ_AHEAD).min(self.index.body_len()))?;
            let out = window[..end - start].to_vec();
            self.state.window_start = start;
            self.state.window = window;
            return Some(out);
        }
        self.read(start, end)
    }

    /// Bytes `start..end` read from the file.
    fn read(&self, start: usize, end: usize) -> Option<Vec<u8>> {
        let end = end.min(self.index.body_len());
        if start > end {
            return None;
        }
        let mut buf = vec![0u8; end - start];
        let mut done = 0;
        while done < buf.len() {
            match read_at(&self.state.file, &mut buf[done..], (self.index.header + start + done) as u64) {
                Ok(0) => return None,
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        Some(buf)
    }

    /// Object `id` as lopdf would have loaded it, or `None`.
    pub(crate) fn get(&mut self, id: ObjectId) -> Option<Object> {
        self.get_seen(id, &mut HashSet::new(), false)
    }

    /// Like [`Self::get`], without reading the data of streams (`None` for
    /// them): for looking through dictionaries.
    fn get_dict(&mut self, id: ObjectId) -> Option<Object> {
        self.get_seen(id, &mut HashSet::new(), true)
    }

    /// Like [`Self::get`], with a stream's dictionary only (its data is not
    /// read: the stream comes back empty). Not to be kept in a document.
    fn get_head(&mut self, id: ObjectId) -> Option<Object> {
        self.state.head = None;
        if let Some(o) = self.get_seen(id, &mut HashSet::new(), true) {
            return Some(o);
        }
        let (found, dict) = self.state.head.take()?;
        (found == id).then(|| Object::Stream(Stream { dict, content: Vec::new(), allows_compression: true, start_position: None }))
    }

    fn get_seen(&mut self, id: ObjectId, seen: &mut HashSet<ObjectId>, shallow: bool) -> Option<Object> {
        if !seen.insert(id) {
            return None;
        }
        match *self.index.skeleton.reference_table.get(id.0)? {
            XrefEntry::Normal { offset, .. } => {
                let (found, object) = self.object_at(offset as usize, seen, shallow)?;
                (found == id).then_some(object)
            }
            XrefEntry::Compressed { container, .. } => self.container(container)?.get(&id).cloned(),
            XrefEntry::Free | XrefEntry::UnusableFree => None,
        }
    }

    /// The objects of object stream `number`.
    fn container(&mut self, number: u32) -> Option<Arc<BTreeMap<ObjectId, Object>>> {
        if let Some(c) = self.state.containers.get(&number) {
            return c.clone();
        }
        // Not all kept: those read are dropped (not those being read).
        if self.state.containers.len() >= CONTAINERS_KEPT {
            self.state.containers.retain(|_, c| c.is_none());
        }
        // Being read (a length inside itself): nothing.
        self.state.containers.insert(number, None);
        let members = match self.index.skeleton.reference_table.get(number) {
            Some(XrefEntry::Normal { offset, .. }) => {
                let offset = *offset as usize;
                self.object_at(offset, &mut HashSet::new(), false).and_then(|(_, o)| {
                    let stream = o.as_stream().ok()?;
                    let os = lopdf::ObjectStream::new_with_limit(stream, Some(lopdf::DEFAULT_MAX_DECOMPRESSED_SIZE)).ok()?;
                    Some(Arc::new(os.objects))
                })
            }
            _ => None,
        };
        self.state.containers.insert(number, members.clone());
        members
    }

    /// The object at `offset`, with the number it is given there.
    fn object_at(&mut self, offset: usize, seen: &mut HashSet<ObjectId>, shallow: bool) -> Option<(ObjectId, Object)> {
        let end = self.index.object_end(offset);
        if offset > end {
            return None;
        }
        // Looking through dictionaries, the start of the object is enough.
        let first_end = if shallow { end.min(offset + 8192) } else { end };
        let window = self.bytes(offset, first_end)?;
        let mut parsed = self.parse_object(&window, offset, end, seen, shallow);
        if parsed == Err(Unread::Bad) && first_end < end {
            let window = self.bytes(offset, end)?;
            parsed = self.parse_object(&window, offset, end, seen, shallow);
        }
        // lopdf parses against the whole file; `end` only bounds the search
        // for a stream's end. The object normally ends before `end`; if not
        // (offsets out of order), the rest of the file is read.
        if parsed == Err(Unread::Bad) && !shallow && end < self.index.body_len() {
            let window = self.bytes(offset, self.index.body_len())?;
            parsed = self.parse_object(&window, offset, end, seen, shallow);
        }
        let (id, mut object) = parsed.ok()?;
        // A stream whose length was unknown when it was read: lopdf takes its
        // data once every object is loaded, by the length found then.
        if let Object::Stream(s) = &mut object {
            if let (Some(start), true) = (s.start_position, s.content.is_empty()) {
                let length = match s.dict.get(b"Length") {
                    // A length is a number: a stream there is no length (and is not read).
                    Ok(Object::Reference(r)) => self.get_seen(*r, &mut HashSet::new(), true),
                    Ok(o) => Some(o.clone()),
                    Err(_) => None,
                };
                let length = length.and_then(|o| match o {
                    Object::Integer(i) => Some(i),
                    Object::Real(r) if r.fract() == 0.0 && r >= -(2f32.powi(63)) && r < 2f32.powi(63) => Some(r as i64),
                    _ => None,
                });
                if let Some(length) = length.and_then(|l| usize::try_from(l).ok()) {
                    if start + length <= self.index.body_len() {
                        if let Some(data) = self.bytes(start, start + length) {
                            s.set_content(data);
                        }
                    }
                }
            }
        }
        Some((id, object))
    }

    fn parse_object(&mut self, window: &[u8], offset: usize, end: usize, seen: &mut HashSet<ObjectId>, shallow: bool) -> Result<(ObjectId, Object), Unread> {
        let input = space(window);
        let (input, id) = object_id(input).map_err(|_| Unread::Bad)?;
        let input = space(input.strip_prefix(b"obj").ok_or(Unread::Bad)?);
        let object_offset = offset + (window.len() - input.len());
        let mut ctx = StreamCtx { reader: self, seen, shallow, stream: None, start: object_offset, input_len: input.len(), bound: end.saturating_sub(object_offset) };
        let parsed = top_object(input, &mut ctx);
        let stream = ctx.stream.take();
        match parsed {
            Ok((_, object)) => Ok((id, object)),
            Err(_) => match stream {
                Some(dict) => {
                    self.state.head = Some((id, dict));
                    Err(Unread::Stream)
                }
                None => Err(Unread::Bad),
            },
        }
    }
}

/// Why an object was not read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unread {
    /// Not a well-formed object (in the bytes read).
    Bad,
    /// A stream, when only dictionaries were looked for.
    Stream,
}

/// What reading a stream needs: its length may be another object, and its
/// end may have to be searched for.
struct StreamCtx<'r, 'a, 's> {
    reader: &'r mut Reader<'a>,
    seen: &'s mut HashSet<ObjectId>,
    shallow: bool,
    /// The dictionary of a stream met while only dictionaries are read.
    stream: Option<Dictionary>,
    /// Offset of the object's value in the file.
    start: usize,
    /// Length of the input the value is parsed from.
    input_len: usize,
    /// How far from the value's start the stream's end may be searched for.
    bound: usize,
}

// ---------------------------------------------------------------------------
// The parser: lopdf's rules (parser/mod.rs), written without nom.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fail {
    /// The input is not this kind of object (another may be tried).
    Error,
    /// The input is wrong (nothing else is tried).
    Failure,
}

type Parsed<'a, T> = Result<(&'a [u8], T), Fail>;

fn is_whitespace(c: u8) -> bool {
    b" \t\n\r\0\x0C".contains(&c)
}

fn is_delimiter(c: u8) -> bool {
    b"()<>[]{}/%".contains(&c)
}

fn is_regular(c: u8) -> bool {
    !is_whitespace(c) && !is_delimiter(c)
}

fn is_direct_literal_string(c: u8) -> bool {
    !b"()\\\r\n".contains(&c)
}

fn eol(i: &[u8]) -> Option<&[u8]> {
    i.strip_prefix(b"\r\n").or_else(|| i.strip_prefix(b"\n")).or_else(|| i.strip_prefix(b"\r"))
}

fn comment(i: &[u8]) -> Option<&[u8]> {
    let i = i.strip_prefix(b"%")?;
    let n = i.iter().take_while(|c| !b"\r\n".contains(c)).count();
    eol(&i[n..])
}

/// White space and comments.
fn space(mut i: &[u8]) -> &[u8] {
    loop {
        let blanks = i.iter().take_while(|&&c| is_whitespace(c)).count();
        if blanks > 0 {
            i = &i[blanks..];
        } else if let Some(rest) = i.first().filter(|&&c| c == b'%').and_then(|_| comment(i)) {
            i = rest;
        } else {
            return i;
        }
    }
}

fn white_space(i: &[u8]) -> &[u8] {
    &i[i.iter().take_while(|&&c| is_whitespace(c)).count()..]
}

fn digits(i: &[u8]) -> (&[u8], &[u8]) {
    let n = i.iter().take_while(|c| c.is_ascii_digit()).count();
    (&i[n..], &i[..n])
}

fn digits_value(d: &[u8]) -> Option<u64> {
    d.iter().try_fold(0u64, |v, &c| v.checked_mul(10)?.checked_add(u64::from(c - b'0')))
}

fn unsigned<T: TryFrom<u64>>(i: &[u8]) -> Parsed<'_, T> {
    let (rest, d) = digits(i);
    if d.is_empty() {
        return Err(Fail::Error);
    }
    digits_value(d).and_then(|v| T::try_from(v).ok()).map(|v| (rest, v)).ok_or(Fail::Error)
}

fn sign(i: &[u8]) -> (&[u8], bool) {
    match i.split_first() {
        Some((b'+', rest)) => (rest, false),
        Some((b'-', rest)) => (rest, true),
        _ => (i, false),
    }
}

fn integer(i: &[u8]) -> Parsed<'_, i64> {
    let (rest, negative) = sign(i);
    let (rest, d) = digits(rest);
    if d.is_empty() {
        return Err(Fail::Error);
    }
    let value = digits_value(d).and_then(|m| if negative { 0i64.checked_sub_unsigned(m) } else { i64::try_from(m).ok() });
    value.map(|v| (rest, v)).ok_or(Fail::Error)
}

fn real(i: &[u8]) -> Parsed<'_, f32> {
    let (rest, _) = sign(i);
    let (after, d) = digits(rest);
    let rest = if !d.is_empty() {
        let r = after.strip_prefix(b".").ok_or(Fail::Error)?;
        digits(r).0
    } else {
        let r = rest.strip_prefix(b".").ok_or(Fail::Error)?;
        let (r, d) = digits(r);
        if d.is_empty() {
            return Err(Fail::Error);
        }
        r
    };
    // A minus sign inside the fraction (`0.00-4142502`) is ignored.
    let n = rest.iter().take_while(|&&c| c == b'-' || c.is_ascii_digit()).count();
    let (fraction, rest) = rest.split_at(n);
    let text = &i[..i.len() - rest.len()];
    let value = if fraction.contains(&b'-') {
        let (first, others) = text.split_at(1);
        let mut v = first.to_vec();
        v.extend(others.iter().filter(|&&c| c != b'-'));
        std::str::from_utf8(&v).ok().and_then(|s| s.parse::<f32>().ok())
    } else {
        std::str::from_utf8(text).ok().and_then(|s| s.parse::<f32>().ok())
    };
    value.map(|v| (rest, v)).ok_or(Fail::Error)
}

fn hex_value(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|v| v as u8)
}

fn name(i: &[u8]) -> Parsed<'_, Vec<u8>> {
    let mut i = i.strip_prefix(b"/").ok_or(Fail::Error)?;
    let mut bytes = Vec::new();
    loop {
        let run = i.iter().position(|&c| c == b'#' || !is_regular(c)).unwrap_or(i.len());
        bytes.extend_from_slice(&i[..run]);
        i = &i[run..];
        match i.split_first() {
            Some((b'#', escape)) if escape.len() >= 2 => match (hex_value(escape[0]), hex_value(escape[1])) {
                (Some(h), Some(l)) => {
                    bytes.push((h << 4) | l);
                    i = &escape[2..];
                }
                _ => return Ok((i, bytes)),
            },
            _ => return Ok((i, bytes)),
        }
    }
}

/// `\` and what follows: a byte, or nothing (a line continuation).
fn escape_sequence(i: &[u8]) -> Option<(&[u8], Option<u8>)> {
    let i = i.strip_prefix(b"\\")?;
    let octal = i.iter().take(3).take_while(|c| (b'0'..=b'7').contains(c)).count();
    if octal > 0 {
        let v = i[..octal].iter().fold(0u16, |v, &c| v * 8 + u16::from(c - b'0'));
        return Some((&i[octal..], Some(v as u8)));
    }
    if let Some(rest) = eol(i) {
        return Some((rest, None));
    }
    let (&c, rest) = i.split_first()?;
    let byte = match c {
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'b' => b'\x08',
        b'f' => b'\x0C',
        c => c,
    };
    Some((rest, Some(byte)))
}

fn inner_literal_string(mut i: &[u8], depth: usize) -> (&[u8], Vec<u8>) {
    let mut out = Vec::new();
    loop {
        let run = i.iter().take_while(|&&c| is_direct_literal_string(c)).count();
        if run > 0 {
            out.extend_from_slice(&i[..run]);
            i = &i[run..];
        } else if let Some((rest, e)) = escape_sequence(i) {
            out.extend(e);
            i = rest;
        } else if let Some(rest) = eol(i) {
            out.push(b'\n');
            i = rest;
        } else if let Some((rest, nested)) = nested_literal_string(i, depth) {
            out.extend_from_slice(&nested);
            i = rest;
        } else {
            return (i, out);
        }
    }
}

fn nested_literal_string(i: &[u8], depth: usize) -> Option<(&[u8], Vec<u8>)> {
    if depth == 0 {
        return None;
    }
    let i = i.strip_prefix(b"(")?;
    let (i, mut content) = inner_literal_string(i, depth - 1);
    let i = i.strip_prefix(b")")?;
    content.insert(0, b'(');
    content.push(b')');
    Some((i, content))
}

fn literal_string(i: &[u8]) -> Parsed<'_, Vec<u8>> {
    let i = i.strip_prefix(b"(").ok_or(Fail::Error)?;
    let (i, content) = inner_literal_string(i, MAX_BRACKET);
    let i = i.strip_prefix(b")").ok_or(Fail::Error)?;
    Ok((i, content))
}

fn hexadecimal_string(i: &[u8]) -> Parsed<'_, Object> {
    let mut i = i.strip_prefix(b"<").ok_or(Fail::Error)?;
    let mut out: Vec<u8> = Vec::new();
    let mut half = false;
    loop {
        let r = white_space(i);
        match r.first().and_then(|&c| hex_value(c)) {
            Some(v) => {
                if half {
                    *out.last_mut().unwrap() |= v;
                } else {
                    out.push(v << 4);
                }
                half = !half;
                i = &r[1..];
            }
            None => break,
        }
    }
    let i = white_space(i).strip_prefix(b">").ok_or(Fail::Error)?;
    Ok((i, Object::String(out, lopdf::StringFormat::Hexadecimal)))
}

fn object_id(i: &[u8]) -> Parsed<'_, ObjectId> {
    let (i, n) = unsigned::<u32>(i)?;
    let i = space(i);
    let (i, g) = unsigned::<u16>(i)?;
    Ok((space(i), (n, g)))
}

fn reference(i: &[u8]) -> Parsed<'_, Object> {
    let (i, id) = object_id(i)?;
    let i = i.strip_prefix(b"R").ok_or(Fail::Error)?;
    Ok((i, Object::Reference(id)))
}

fn array(i: &[u8], depth: usize) -> Parsed<'_, Vec<Object>> {
    let mut i = space(i.strip_prefix(b"[").ok_or(Fail::Error)?);
    let mut items = Vec::new();
    loop {
        match direct_object(i, depth) {
            Ok((rest, o)) => {
                items.push(o);
                i = rest;
            }
            Err(Fail::Error) => break,
            Err(Fail::Failure) => return Err(Fail::Failure),
        }
    }
    let i = i.strip_prefix(b"]").ok_or(Fail::Error)?;
    Ok((i, items))
}

fn dictionary(i: &[u8], depth: usize) -> Parsed<'_, Dictionary> {
    let mut i = space(i.strip_prefix(b"<<").ok_or(Fail::Error)?);
    let mut dict = Dictionary::new();
    while let Ok((after_name, key)) = name(i) {
        match direct_object(space(after_name), depth) {
            Ok((rest, value)) => {
                dict.set(key, value);
                i = rest;
            }
            Err(Fail::Error) => break,
            Err(Fail::Failure) => return Err(Fail::Failure),
        }
    }
    let i = i.strip_prefix(b">>").ok_or(Fail::Error)?;
    Ok((i, dict))
}

fn direct_objects(i: &[u8], depth: usize) -> Parsed<'_, Object> {
    match i.first() {
        Some(b'n') => i.strip_prefix(b"null").map(|r| (r, Object::Null)).ok_or(Fail::Error),
        Some(b't') => i.strip_prefix(b"true").map(|r| (r, Object::Boolean(true))).ok_or(Fail::Error),
        Some(b'f') => i.strip_prefix(b"false").map(|r| (r, Object::Boolean(false))).ok_or(Fail::Error),
        Some(b'0'..=b'9') => reference(i).or_else(|_| real(i).map(|(r, v)| (r, Object::Real(v)))).or_else(|_| integer(i).map(|(r, v)| (r, Object::Integer(v)))),
        Some(b'+' | b'-' | b'.') => real(i).map(|(r, v)| (r, Object::Real(v))).or_else(|_| integer(i).map(|(r, v)| (r, Object::Integer(v)))),
        Some(b'/') => name(i).map(|(r, n)| (r, Object::Name(n))),
        Some(b'(') => literal_string(i).map(|(r, s)| (r, Object::string_literal(s))),
        Some(b'<') => match hexadecimal_string(i) {
            Ok(v) => Ok(v),
            Err(_) => dictionary(i, depth).map(|(r, d)| (r, Object::Dictionary(d))),
        },
        Some(b'[') => array(i, depth).map(|(r, a)| (r, Object::Array(a))),
        _ => Err(Fail::Error),
    }
}

fn direct_object(i: &[u8], depth: usize) -> Parsed<'_, Object> {
    if depth == 0 {
        return Err(Fail::Failure);
    }
    let (rest, o) = direct_objects(i, depth - 1)?;
    Ok((space(rest), o))
}

/// The `stream` keyword and its end of line: the data follows.
fn stream_keyword(i: &[u8]) -> Option<&[u8]> {
    let i = space(i).strip_prefix(b"stream")?;
    let n = i.iter().take_while(|&&c| c == b' ' || c == b'\t').count();
    eol(&i[n..])
}

/// The value of an indirect object (a stream's data read too).
fn top_object<'i>(input: &'i [u8], ctx: &mut StreamCtx) -> Parsed<'i, Object> {
    let (rest, object) = if input.starts_with(b"<<") {
        let (after, dict) = dictionary(input, MAX_NESTING_DEPTH)?;
        match stream_keyword(after) {
            Some(data) => {
                if ctx.shallow {
                    ctx.stream = Some(dict);
                    return Err(Fail::Failure);
                }
                stream(data, dict, ctx)?
            }
            None => (after, Object::Dictionary(dict)),
        }
    } else {
        direct_objects(input, MAX_NESTING_DEPTH)?
    };
    Ok((space(rest), object))
}

fn stream<'i>(data: &'i [u8], dict: Dictionary, ctx: &mut StreamCtx) -> Parsed<'i, Object> {
    let length = match dict.get(b"Length") {
        Ok(Object::Reference(id)) => ctx.reader.get_seen(*id, ctx.seen, true).and_then(|o| o.as_i64().ok()),
        Ok(o) => o.as_i64().ok(),
        Err(_) => None,
    };
    let Some(length) = length else {
        // Read later, by the length found once every object is loaded.
        let position = ctx.start + (ctx.input_len - data.len());
        return Ok((data, Object::Stream(Stream::with_position(dict, position))));
    };
    let length = usize::try_from(length).map_err(|_| Fail::Failure)?;
    if data.len() >= length {
        let after = &data[length..];
        let after = eol(after).unwrap_or(after);
        if let Some(rest) = after.strip_prefix(b"endstream") {
            return Ok((rest, Object::Stream(Stream::new(dict, data[..length].to_vec()))));
        }
    }
    // The length is wrong: the data ends at the one `endstream` followed by
    // `endobj` before the next object.
    let data_offset = ctx.input_len - data.len();
    let scan_end = ctx.bound.saturating_sub(data_offset).min(data.len());
    match recover_stream_length(&data[..scan_end]) {
        Some((rest, content)) => Ok((rest, Object::Stream(Stream::new(dict, content.to_vec())))),
        None => Err(Fail::Failure),
    }
}

fn recover_stream_length(input: &[u8]) -> Option<(&[u8], &[u8])> {
    const ENDSTREAM: &[u8] = b"endstream";
    let mut recovered = None;
    for (position, candidate) in input.windows(ENDSTREAM.len()).enumerate() {
        if candidate != ENDSTREAM {
            continue;
        }
        let before = &input[..position];
        let data_end = if before.ends_with(b"\r\n") {
            position - 2
        } else if before.ends_with(b"\n") || before.ends_with(b"\r") {
            position - 1
        } else {
            continue;
        };
        let after = &input[position + ENDSTREAM.len()..];
        let Some(after_endobj) = space(after).strip_prefix(b"endobj") else { continue };
        if after_endobj.first().is_some_and(|&c| !is_whitespace(c)) {
            continue;
        }
        if recovered.is_some() {
            return None;
        }
        recovered = Some((after, &input[..data_end]));
    }
    recovered
}

// ---------------------------------------------------------------------------
// Partial documents
// ---------------------------------------------------------------------------

/// The objects `object` refers to.
fn refs(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(a) => a.iter().for_each(|o| refs(o, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, o)| refs(o, out)),
        Object::Stream(s) => s.dict.iter().for_each(|(_, o)| refs(o, out)),
        _ => {}
    }
}

fn dict_refs(d: &Dictionary, skip: &[&[u8]], out: &mut Vec<ObjectId>) {
    for (k, v) in d.iter() {
        if !skip.contains(&k.as_slice()) {
            refs(v, out);
        }
    }
}

/// A document with only some of its pages' objects read.
pub(crate) struct Partial {
    index: Arc<Index>,
    /// The objects read so far, as they are in the file.
    pub(crate) base: Document,
    /// Pages whose contents, resources and annotations are read.
    full: HashSet<ObjectId>,
    /// The pages in order, as lopdf finds them in the page tree.
    pages: Vec<ObjectId>,
    /// The reader's file and what it has read, for the next page read.
    state: Option<ReadState>,
    /// Objects of fonts, never forgotten (see [`Self::forget`]).
    fonts: HashSet<ObjectId>,
    /// Objects read by [`Self::head`].
    heads: HashMap<ObjectId, Option<Object>>,
}

impl Partial {
    /// The document with the catalog, the page tree and pages `pages` (0-based) read.
    pub(crate) fn open(index: Arc<Index>, pages: &[usize]) -> Option<Partial> {
        let mut base = index.skeleton.clone();
        base.objects = BTreeMap::new();
        let mut reader = index.reader()?;
        let root = base.trailer.get(b"Root").ok()?.as_reference().ok()?;
        let catalog = reader.get(root)?;
        let tree = catalog.as_dict().ok()?.get(b"Pages").ok()?.as_reference().ok()?;
        base.objects.insert(root, catalog);
        // The page tree, as lopdf walks it: nodes of type Pages are gone into,
        // every other kid is a page (read alone).
        let mut nodes = Vec::new();
        let mut stack = vec![(tree, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            if base.objects.contains_key(&id) {
                continue;
            }
            let Some(node) = reader.get(id) else { continue };
            let is_node = id == tree || node.as_dict().ok().and_then(|d| d.get_type().ok()) == Some(b"Pages".as_slice());
            let kids = if is_node && depth < 256 {
                let kids = node.as_dict().ok().and_then(|d| d.get(b"Kids").ok()).cloned();
                match kids {
                    Some(Object::Reference(r)) => {
                        let array = reader.get(r);
                        if let Some(a) = &array {
                            base.objects.insert(r, a.clone());
                        }
                        array
                    }
                    other => other,
                }
            } else {
                None
            };
            base.objects.insert(id, node);
            if is_node {
                nodes.push(id);
            }
            if let Some(Object::Array(kids)) = kids {
                for kid in kids.iter().rev() {
                    if let Ok(k) = kid.as_reference() {
                        stack.push((k, depth + 1));
                    }
                }
            }
        }
        let mut roots = Vec::new();
        dict_refs(base.objects.get(&root)?.as_dict().ok()?, &[b"Pages"], &mut roots);
        if let Ok(info) = base.trailer.get(b"Info") {
            refs(info, &mut roots);
        }
        for n in &nodes {
            if let Some(Object::Dictionary(d)) = base.objects.get(n) {
                dict_refs(d, &[b"Kids", b"Parent"], &mut roots);
            }
        }
        let mut p = Partial { index: index.clone(), base, full: HashSet::new(), pages: Vec::new(), state: None, fonts: HashSet::new(), heads: HashMap::new() };
        p.load(&mut reader, roots);
        p.pages = p.base.page_iter().collect();
        for &page in pages {
            if let Some(&id) = p.pages.get(page) {
                p.load_page(&mut reader, id);
            }
        }
        p.state = Some(reader.state);
        Some(p)
    }

    /// Object `id` as it is in the file, but a stream without its data: for
    /// looking at dictionaries (resources) without reading what pages draw.
    pub(crate) fn head(&mut self, id: ObjectId) -> Option<Object> {
        if let Some(o) = self.heads.get(&id) {
            return o.clone();
        }
        let o = self.with_reader(|_, r| r.get_head(id)).flatten();
        self.heads.insert(id, o.clone());
        o
    }

    /// Runs `f` with the reader, as it was left.
    fn with_reader<R>(&mut self, f: impl FnOnce(&mut Self, &mut Reader) -> R) -> Option<R> {
        let index = self.index.clone();
        let mut reader = match self.state.take() {
            Some(state) => index.resume(state),
            None => index.reader()?,
        };
        let out = f(self, &mut reader);
        self.state = Some(reader.state);
        Some(out)
    }

    /// Reads what `roots` lead to (not further pages); returns the objects read.
    fn load(&mut self, reader: &mut Reader, roots: Vec<ObjectId>) -> Vec<ObjectId> {
        let mut queue: VecDeque<ObjectId> = roots.into();
        let mut added = Vec::new();
        while let Some(id) = queue.pop_front() {
            if self.base.objects.contains_key(&id) {
                continue;
            }
            let Some(object) = reader.get(id) else { continue };
            let mut next = Vec::new();
            refs(&object, &mut next);
            queue.extend(next);
            self.base.objects.insert(id, object);
            added.push(id);
        }
        added
    }

    fn load_page(&mut self, reader: &mut Reader, id: ObjectId) -> Vec<ObjectId> {
        if !self.full.insert(id) {
            return Vec::new();
        }
        let mut roots = Vec::new();
        match self.base.objects.get(&id) {
            Some(Object::Dictionary(d)) => dict_refs(d, &[b"Parent"], &mut roots),
            Some(Object::Stream(s)) => dict_refs(&s.dict, &[b"Parent"], &mut roots),
            _ => {}
        }
        self.load(reader, roots)
    }

    /// Reads page `page` (0-based) with what it uses, into `doc` too (objects
    /// `doc` already has are kept as they are). Returns the objects added to `doc`.
    pub(crate) fn ensure_page(&mut self, doc: &mut Document, page: usize) -> Vec<ObjectId> {
        let Some(&id) = self.pages.get(page) else { return Vec::new() };
        if self.full.contains(&id) {
            return Vec::new();
        }
        let Some(added) = self.with_reader(|p, reader| p.load_page(reader, id)) else { return Vec::new() };
        let mut into_doc = Vec::new();
        for a in added {
            if let std::collections::btree_map::Entry::Vacant(e) = doc.objects.entry(a) {
                e.insert(self.base.objects[&a].clone());
                into_doc.push(a);
            }
        }
        into_doc
    }

    /// Forgets objects read by [`Self::ensure_page`] for page `page` that
    /// were not changed in `doc` (a page read only to learn from).
    /// Fonts (with what they use) are kept: the next page read to learn
    /// from usually shares them, and they are small next to the contents.
    pub(crate) fn forget(&mut self, doc: &mut Document, page: usize, added: &[ObjectId]) {
        let Some(&page_id) = self.pages.get(page) else { return };
        self.full.remove(&page_id);
        self.add_fonts_of(page_id);
        for id in added {
            if !self.fonts.contains(id) && doc.objects.get(id) == self.base.objects.get(id) {
                doc.objects.remove(id);
                self.base.objects.remove(id);
            }
        }
    }

    /// Adds the objects the fonts of page `page_id` are made of (in its own
    /// resources and those of the forms it draws) to [`Self::fonts`].
    fn add_fonts_of(&mut self, page_id: ObjectId) {
        fn deref<'a>(objects: &'a BTreeMap<ObjectId, Object>, o: &'a Object) -> Option<&'a Object> {
            match o {
                Object::Reference(r) => objects.get(r),
                other => Some(other),
            }
        }
        let objects = &self.base.objects;
        let get = |o| deref(objects, o);
        let mut font_roots = Vec::new();
        let mut seen = HashSet::new();
        let mut resources: Vec<&Object> = match objects.get(&page_id) {
            Some(Object::Dictionary(d)) => d.get(b"Resources").ok().into_iter().collect(),
            _ => Vec::new(),
        };
        while let Some(r) = resources.pop() {
            if let Object::Reference(id) = r {
                if !seen.insert(*id) {
                    continue;
                }
            }
            let Some(Object::Dictionary(res)) = get(r) else { continue };
            if let Ok(f) = res.get(b"Font") {
                refs(f, &mut font_roots);
                if let Some(f) = get(f) {
                    refs(f, &mut font_roots);
                }
            }
            if let Some(Object::Dictionary(x)) = res.get(b"XObject").ok().and_then(get) {
                for (_, v) in x.iter() {
                    let Ok(id) = v.as_reference() else { continue };
                    if !seen.insert(id) {
                        continue;
                    }
                    if let Some(Object::Stream(form)) = objects.get(&id) {
                        if let Ok(r) = form.dict.get(b"Resources") {
                            resources.push(r);
                        }
                    }
                }
            }
        }
        while let Some(id) = font_roots.pop() {
            if !self.fonts.insert(id) {
                continue;
            }
            if let Some(o) = objects.get(&id) {
                refs(o, &mut font_roots);
            }
        }
    }

    /// Reads every dictionary of the file (not streams) for which `test`
    /// holds, with what it uses, into `doc` too: for code that looks through
    /// all objects for ones it marked. Only objects whose bytes contain
    /// `marker` (how the mark is written) are looked at, and those in object
    /// streams.
    pub(crate) fn load_matching(&mut self, doc: &mut Document, marker: &[u8], test: impl Fn(&Dictionary) -> bool) {
        for a in self.read_matching(marker, test) {
            doc.objects.entry(a).or_insert_with(|| self.base.objects[&a].clone());
        }
    }

    /// [`Self::load_matching`] into [`Self::base`] only; returns the objects read.
    fn read_matching(&mut self, marker: &[u8], test: impl Fn(&Dictionary) -> bool) -> Vec<ObjectId> {
        let index = self.index.clone();
        let added = self.with_reader(|p, reader| {
            let mut found = Vec::new();
            for id in index.objects_containing(reader, marker) {
                if p.base.objects.contains_key(&id) {
                    continue;
                }
                if reader.get_dict(id).is_some_and(|o| o.as_dict().is_ok_and(&test)) {
                    found.push(id);
                }
            }
            p.load(reader, found)
        });
        added.unwrap_or_default()
    }
}

/// The objects of a file read one at a time as they are asked for, streams
/// without their data, and its page tree: for looking through dictionaries
/// (annotations) without loading the whole file.
pub(crate) struct Heads {
    partial: Partial,
}

impl Heads {
    /// `None` when the file is to be loaded whole.
    pub(crate) fn open(path: &Path, password: Option<&str>) -> Option<Heads> {
        Some(Heads { partial: Partial::open(index(path, password)?, &[])? })
    }

    /// The page objects, in page order.
    pub(crate) fn pages(&self) -> &[ObjectId] {
        &self.partial.pages
    }

    /// Object `id` (a stream without its data), followed to what it refers
    /// to if it is a reference, as lopdf's `get_object` does.
    pub(crate) fn get(&mut self, id: ObjectId) -> Option<Object> {
        let mut seen = HashSet::new();
        let mut id = id;
        loop {
            let o = match self.partial.base.objects.get(&id) {
                Some(o) => o.clone(),
                None => self.partial.head(id)?,
            };
            match o {
                // A loop of references: lopdf gives up too.
                Object::Reference(next) if !seen.insert(next) => return None,
                Object::Reference(next) => id = next,
                o => return Some(o),
            }
        }
    }
}

/// The dictionaries of `path` for which `test` holds, with all they use
/// (stream data too), in a document that has nothing else but the page
/// tree: for code that looks through all objects for one kind (fonts).
/// Only objects whose bytes contain `marker` are looked at, and those in
/// object streams. `None` when the file is to be loaded whole.
pub(crate) fn load_matching(path: &Path, password: Option<&str>, marker: &[u8], test: impl Fn(&Dictionary) -> bool) -> Option<Document> {
    let mut partial = Partial::open(index(path, password)?, &[])?;
    partial.read_matching(marker, test);
    Some(std::mem::take(&mut partial.base))
}

/// The index of `path`, kept for the next call while the file is unchanged.
pub(crate) fn index(path: &Path, password: Option<&str>) -> Option<Arc<Index>> {
    static LAST: std::sync::Mutex<Option<Arc<Index>>> = std::sync::Mutex::new(None);
    if password.is_some_and(|p| !p.is_empty()) || std::env::var_os(FULL_LOAD_ENV).is_some() {
        return None;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = last.as_ref().filter(|i| i.describes(path)) {
        return Some(i.clone());
    }
    let i = Arc::new(Index::open(path, password)?);
    // Changed while it was read: not kept.
    if i.describes(path) {
        *last = Some(i.clone());
    }
    Some(i)
}

/// Every object of `path`, read the way [`Partial`] reads them, for
/// comparing with lopdf's loading (tests).
#[doc(hidden)]
pub fn read_all_for_test(path: &Path) -> Option<BTreeMap<ObjectId, Object>> {
    let index = Index::open(path, None)?;
    let mut reader = index.reader()?;
    let mut out = BTreeMap::new();
    for n in index.object_numbers() {
        let id = match index.skeleton.reference_table.get(n)? {
            XrefEntry::Normal { generation, .. } => (n, *generation),
            _ => (n, 0),
        };
        if let Some(o) = reader.get(id) {
            out.insert(id, o);
        }
    }
    Some(out)
}
