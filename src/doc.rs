//! File loading and line indexing.

use memmap2::Mmap;
use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

enum Data {
    Mapped(Mmap),
    /// Part of a mapped file: a file stored in a tar.
    MappedRange(Mmap, std::ops::Range<usize>),
    Owned(Vec<u8>),
    /// A table converted from a data file, kept for reopening.
    Shared(std::sync::Arc<[u8]>),
    /// A bgzip file, decompressed a block at a time as it's read.
    Bgzf(crate::bgzf::Bgzf),
}

impl Data {
    /// All of the bytes, if they're in one place.
    fn slice(&self) -> Option<&[u8]> {
        match self {
            Data::Mapped(m) => Some(&m[..]),
            Data::MappedRange(m, r) => Some(&m[r.clone()]),
            Data::Owned(v) => Some(v),
            Data::Shared(b) => Some(b),
            Data::Bgzf(_) => None,
        }
    }

    fn len(&self) -> usize {
        match self {
            Data::Bgzf(g) => g.len(),
            d => d.slice().map_or(0, <[u8]>::len),
        }
    }

    /// Bytes `range`, cut to the length.
    fn read(&self, range: std::ops::Range<usize>) -> Cow<'_, [u8]> {
        match self {
            Data::Bgzf(g) => g.read(range),
            d => {
                let data = d.slice().unwrap_or_default();
                let end = range.end.min(data.len());
                Cow::Borrowed(&data[range.start.min(end)..end])
            }
        }
    }

    /// Hands `f` bytes `range` (cut to the length) in pieces, each with
    /// its offset, until it says it's done: in one piece if they're in one
    /// place, otherwise a bgzip block at a time, kept if `keep`.
    fn walk(
        &self,
        range: std::ops::Range<usize>,
        keep: bool,
        mut f: impl FnMut(usize, &[u8]) -> bool,
    ) {
        let end = range.end.min(self.len());
        let mut at = range.start.min(end);
        match self {
            Data::Bgzf(g) => {
                while at < end {
                    let Some((start, text)) = g.block_at(at, keep) else {
                        return;
                    };
                    let stop = (end - start).min(text.len());
                    if f(at, &text[at - start..stop]) {
                        return;
                    }
                    at = start + stop;
                }
            }
            d => {
                if at < end {
                    f(at, &d.slice().unwrap_or_default()[at..end]);
                }
            }
        }
    }

    /// Where the `n`th line break at or after `from` is, counting from 0.
    fn nth_break(&self, from: usize, mut n: usize) -> Option<usize> {
        let mut found = None;
        self.walk(from..usize::MAX, true, |at, piece| {
            for p in memchr::memchr_iter(b'\n', piece) {
                if n == 0 {
                    found = Some(at + p);
                    return true;
                }
                n -= 1;
            }
            false
        });
        found
    }

    /// How many line breaks there are in `range`.
    fn count_breaks(&self, range: std::ops::Range<usize>) -> usize {
        let mut count = 0;
        self.walk(range, true, |_, piece| {
            count += memchr::memchr_iter(b'\n', piece).count();
            false
        });
        count
    }
}

/// What a document lyst converted to text was.
#[derive(Clone, Debug)]
pub struct Converted {
    /// The format: "RTF".
    pub from: &'static str,
    /// Labeled details from the file: title, author, dates.
    pub details: Vec<(&'static str, String)>,
}

/// What a document lyst reformatted (minified JSON or XML, indented) was.
pub struct Reformatted {
    pub kind: crate::reformat::Kind,
    /// The document as it was, shown again by `P`.
    pub original: Box<Document>,
    /// For each line, the offset in `original` of what starts it.
    pub src: Vec<usize>,
}

/// An immutable view of a file's bytes plus an index of line start offsets.
pub struct Document {
    pub name: String,
    /// Name of the input preprocessor that produced this content, if any.
    pub filter: Option<String>,
    /// Set when this is an archive's table of contents.
    pub archive: Option<std::sync::Arc<crate::archive::Index>>,
    /// Set when this is a table converted from a data file: how to show
    /// it, and what it is ("R data.frame df: 3 rows × 5 columns").
    pub table: Option<(crate::table::Format, String)>,
    /// Why it's shown as it is though it looked like a data file, or isn't
    /// all there (a compressed file too large to hold, or damaged).
    pub note: Option<String>,
    /// Set when lyst decompressed this: how it was compressed, and its
    /// compressed size.
    pub compressed: Option<(crate::compress::Codec, u64)>,
    /// Set when lyst converted this to text itself (an RTF document): from
    /// what, and what the file says about itself, for the info page.
    pub converted: Option<Converted>,
    /// Set when lyst reformatted this: what it was.
    pub reformatted: Option<Reformatted>,
    path: Option<PathBuf>,
    data: Data,
    /// Where its lines start.
    index: LineIndex,
    /// What the file looked like when last read, to tell in follow mode
    /// whether it grew, was rewritten or was replaced.
    stamp: Option<Stamp>,
}

/// What `reload` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reload {
    Unchanged,
    /// Bytes were added at the end; everything before is as it was.
    Appended,
    /// The file was replaced, truncated or rewritten: positions in the old
    /// contents mean nothing in the new.
    Replaced,
}

/// A file's identity, size and modification time, plus copies of its first
/// and last bytes. The copies matter: a mapped file shows any rewrite of
/// itself, so the old contents can't be compared with the new.
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    id: Option<(u64, u64)>,
    len: u64,
    modified: Option<std::time::SystemTime>,
    head: Vec<u8>,
    tail: Vec<u8>,
}

/// Largest file `reload` re-indexes whole to check that it was only
/// appended to; past this, the `Stamp`'s samples are trusted.
const VERIFY_LIMIT: usize = 256 << 20;

/// Bytes of each end of the file kept in a `Stamp`.
const SAMPLE: usize = 256;

impl Stamp {
    fn new(meta: &std::fs::Metadata, data: &[u8]) -> Stamp {
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino()))
        };
        #[cfg(not(unix))]
        let id = None;
        Stamp {
            id,
            len: data.len() as u64,
            modified: meta.modified().ok(),
            head: data[..data.len().min(SAMPLE)].to_vec(),
            tail: data[data.len().saturating_sub(SAMPLE)..].to_vec(),
        }
    }

    /// Same file, same size, same time: nothing to read.
    fn unchanged(&self, meta: &std::fs::Metadata) -> bool {
        let id = Stamp::new(meta, &[]).id;
        self.id == id && self.len == meta.len() && self.modified == meta.modified().ok()
    }

    /// True if `data` is the old contents with bytes added at the end.
    fn appended_to(&self, meta: &std::fs::Metadata, data: &[u8]) -> bool {
        let old = self.len as usize;
        self.id == Stamp::new(meta, &[]).id
            && data.len() > old
            && data.starts_with(&self.head)
            && data[..old].ends_with(&self.tail)
    }
}

impl Document {
    pub fn open(path: &Path) -> io::Result<Self> {
        let data = load(path)?;
        let mut d = Document {
            name: path.display().to_string(),
            filter: None,
            archive: None,
            table: None,
            note: None,
            compressed: None,
            path: Some(path.to_owned()),
            data,
            index: LineIndex::new(),
            stamp: None,
            converted: None,
            reformatted: None,
        };
        d.index_start();
        let bytes = d.data.slice().unwrap_or_default();
        d.stamp = std::fs::metadata(path).ok().map(|m| Stamp::new(&m, bytes));
        Ok(d)
    }

    pub fn from_bytes(name: impl Into<String>, bytes: Vec<u8>) -> Self {
        let mut d = Document {
            name: name.into(),
            filter: None,
            archive: None,
            table: None,
            note: None,
            compressed: None,
            path: None,
            data: Data::Owned(bytes),
            index: LineIndex::new(),
            stamp: None,
            converted: None,
            reformatted: None,
        };
        d.index_start();
        d
    }

    /// Bytes shared with something else that holds them (a decompressed
    /// file that might have been an archive).
    pub fn from_shared(name: impl Into<String>, bytes: std::sync::Arc<[u8]>) -> Self {
        let mut d = Document::from_bytes(name, Vec::new());
        d.data = Data::Shared(bytes);
        d.index_start();
        d
    }

    /// A table converted from a data file.
    pub fn from_table(name: impl Into<String>, t: &crate::data::Table) -> Self {
        let mut d = Document::from_bytes(name, Vec::new());
        d.data = Data::Shared(t.text.clone());
        d.index = LineIndex::new();
        d.index_start();
        d.table = Some((
            t.format
                .unwrap_or_else(|| crate::table::Format::data(t.label)),
            t.about.clone(),
        ));
        d.note = t.note.clone();
        d
    }

    /// A bgzip file, read a block at a time. It isn't reloaded or followed.
    pub fn from_bgzf(name: impl Into<String>, g: crate::bgzf::Bgzf) -> Self {
        let mut d = Document::from_bytes(name, Vec::new());
        d.note = g.note.clone();
        d.data = Data::Bgzf(g);
        d.index = LineIndex::new();
        d.index_start();
        d
    }

    /// The bgzip file this reads, if it is one.
    pub fn bgzf(&self) -> Option<&crate::bgzf::Bgzf> {
        match &self.data {
            Data::Bgzf(g) => Some(g),
            _ => None,
        }
    }

    /// Bytes `start..start + len` of the file at `path`, as a document of
    /// their own (a file inside a tar). It isn't reloaded or followed.
    pub fn open_range(
        name: impl Into<String>,
        path: &Path,
        start: u64,
        len: u64,
    ) -> io::Result<Self> {
        let mut f = File::open(path)?;
        let file_len = f.metadata()?.len();
        let end = start.checked_add(len).filter(|&e| e <= file_len);
        let end = end.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "the archive is cut short")
        })?;
        let data = if len < MAP_THRESHOLD.max(1 << 20) {
            // Small files are simply read.
            use std::io::Seek;
            f.seek(io::SeekFrom::Start(start))?;
            let mut v = Vec::with_capacity(len as usize);
            f.take(len).read_to_end(&mut v)?;
            Data::Owned(v)
        } else {
            // SAFETY: as in `load`.
            let m = unsafe { Mmap::map(&f)? };
            Data::MappedRange(m, start as usize..end as usize)
        };
        let mut d = Document {
            name: name.into(),
            filter: None,
            archive: None,
            table: None,
            note: None,
            compressed: None,
            path: None,
            data,
            index: LineIndex::new(),
            stamp: None,
            converted: None,
            reformatted: None,
        };
        d.index_start();
        Ok(d)
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Bytes `range` of the document, cut to its length. Borrowed unless
    /// the bytes aren't all in one place (a bgzip file).
    pub fn read(&self, range: std::ops::Range<usize>) -> Cow<'_, [u8]> {
        self.data.read(range)
    }

    /// Every byte, for tests.
    #[cfg(test)]
    pub fn all(&self) -> Cow<'_, [u8]> {
        self.read(0..self.len())
    }

    /// The first `n` bytes, or all of them if there are fewer.
    pub fn head(&self, n: usize) -> Cow<'_, [u8]> {
        self.read(0..n)
    }

    /// Writes every byte to `out`.
    pub fn copy_to(&self, out: &mut impl io::Write) -> io::Result<()> {
        match &self.data {
            Data::Bgzf(g) => g.copy_to(out),
            d => out.write_all(d.slice().unwrap_or_default()),
        }
    }

    /// How many lines there are, as far as they've been counted: all of
    /// them once `indexed` says so, and at least that many before.
    pub fn line_count(&self) -> usize {
        self.index.count
    }

    /// Whether every line has been counted. A large document is counted a
    /// piece at a time (`index_for`, `index_lines`, `index_to`), so it can
    /// be shown before that's done.
    pub fn indexed(&self) -> bool {
        self.index.done
    }

    /// How far through the bytes the lines have been counted.
    pub fn indexed_bytes(&self) -> usize {
        self.index.scanned
    }

    /// Counts lines for about `time`. True once all are counted.
    pub fn index_for(&mut self, time: std::time::Duration) -> bool {
        let until = std::time::Instant::now() + time;
        while !self.index.done && std::time::Instant::now() < until {
            self.index_piece();
        }
        self.index.done
    }

    /// Counts lines a piece at a time until there are `n`, or all are
    /// counted, or `stop` says to. True if there are `n` or all are
    /// counted.
    pub fn index_lines(&mut self, n: usize, stop: &mut dyn FnMut(&Document) -> bool) -> bool {
        while self.index.count < n && !self.index.done && !stop(self) {
            self.index_piece();
        }
        self.index.count >= n || self.index.done
    }

    /// Counts lines a piece at a time until the one with byte `off` in it
    /// is counted, or `stop` says to. True if it's counted.
    pub fn index_to(&mut self, off: usize, stop: &mut dyn FnMut(&Document) -> bool) -> bool {
        while self.index.scanned <= off && !self.index.done && !stop(self) {
            self.index_piece();
        }
        self.index.scanned > off || self.index.done
    }

    /// Returns `(start_offset, content)` for line `i`, without the line terminator.
    pub fn line(&self, i: usize) -> (usize, Cow<'_, [u8]>) {
        let start = self.index.start(&self.data, i);
        let nl = self.data.nth_break(start, 0);
        if let Some(nl) = nl.filter(|_| i + 1 < self.index.count) {
            // The next line starts after this one's newline: remember it, so
            // reading lines in order never scans back.
            self.index.cursor.set((i + 1, nl + 1));
        }
        let text = self.data.read(start..nl.unwrap_or(usize::MAX));
        let text = match text {
            Cow::Borrowed(t) => Cow::Borrowed(t.strip_suffix(b"\r").unwrap_or(t)),
            Cow::Owned(mut t) => {
                if t.last() == Some(&b'\r') {
                    t.pop();
                }
                Cow::Owned(t)
            }
        };
        (start, text)
    }

    /// Hands `f` every line in order, from the first: its number and its
    /// text, without the line terminator, until `f` says to stop (false).
    /// Much quicker than `line` for each when the bytes aren't all in one
    /// place, and doesn't need the lines counted.
    pub fn each_line(&self, mut f: impl FnMut(usize, &[u8]) -> bool) {
        let len = self.len();
        let strip = |t: &[u8]| -> usize {
            if t.last() == Some(&b'\r') {
                t.len() - 1
            } else {
                t.len()
            }
        };
        // A line begun in one piece and ended in a later one.
        let mut carry: Vec<u8> = Vec::new();
        let mut i = 0;
        let mut go = true;
        self.data.walk(0..len, false, |_, piece| {
            let mut from = 0;
            for p in memchr::memchr_iter(b'\n', piece) {
                let line = if carry.is_empty() {
                    &piece[from..p]
                } else {
                    carry.extend_from_slice(&piece[from..p]);
                    &carry[..]
                };
                go = f(i, &line[..strip(line)]);
                carry.clear();
                i += 1;
                from = p + 1;
                if !go {
                    return true;
                }
            }
            carry.extend_from_slice(&piece[from..]);
            false
        });
        // The last line, unless the bytes end with a line break (that
        // starts no line), or they're empty (one empty line).
        if go && (!carry.is_empty() || len == 0) {
            f(i, &carry[..strip(&carry)]);
        }
    }

    pub fn line_start(&self, i: usize) -> usize {
        self.index.start(&self.data, i)
    }

    /// Offset one past the end of line `i`, including its terminator.
    pub fn line_end(&self, i: usize) -> usize {
        if i + 1 < self.index.count {
            return self.index.start(&self.data, i + 1);
        }
        self.data
            .nth_break(self.line_start(i), 0)
            .map_or(self.len(), |p| p + 1)
    }

    /// Index of the line containing byte `off`. Past the lines counted so
    /// far, the last one counted.
    pub fn line_of_offset(&self, off: usize) -> usize {
        self.index.line_of(&self.data, off)
    }

    pub fn filtered(mut self, filter: Option<String>) -> Self {
        self.filter = filter;
        self
    }

    /// True if the start of the file contains ANSI escape sequences (CSI).
    pub fn has_ansi(&self) -> bool {
        memchr::memmem::find(&self.head(64 * 1024), b"\x1b[").is_some()
    }

    /// Heuristic: a NUL byte near the start means this is binary.
    pub fn looks_binary(&self) -> bool {
        if self.has_ansi() {
            return false;
        }
        memchr::memchr(0, &self.head(8192)).is_some()
    }

    /// Re-reads the file if it changed, and says how.
    pub fn reload(&mut self) -> io::Result<Reload> {
        let (Some(path), Some(stamp)) = (self.path.clone(), self.stamp.as_ref()) else {
            return Ok(Reload::Unchanged);
        };
        let meta = std::fs::metadata(&path)?;
        if stamp.unchanged(&meta) {
            return Ok(Reload::Unchanged);
        }
        let data = load(&path)?;
        let same_ends = stamp.appended_to(&meta, data.slice().unwrap_or_default());
        self.data = data;
        self.stamp = Some(Stamp::new(&meta, self.data.slice().unwrap_or_default()));
        if self.len() > VERIFY_LIMIT {
            if same_ends {
                // Too big to re-index on every change: trust the samples,
                // keep the line starts and count on from the last one.
                self.index.grew();
                self.index_start();
                return Ok(Reload::Appended);
            }
            self.index = LineIndex::new();
            self.index_start();
            return Ok(Reload::Replaced);
        }
        // Index afresh. It was an append only if every old line start is
        // still one (a line break changed in the middle means it wasn't):
        // the same first lines, starting at the same places.
        let old = std::mem::replace(&mut self.index, LineIndex::new());
        let prefix = self.index.extend(&self.data, usize::MAX, Some(old.count));
        Ok(if same_ends && prefix == Some(old.hash) {
            Reload::Appended
        } else {
            Reload::Replaced
        })
    }

    /// Counts the lines in the first `FIRST` bytes: all of a small
    /// document's, and enough of a large one's to show it.
    fn index_start(&mut self) {
        self.index.extend(&self.data, FIRST, None);
    }

    /// Counts the lines in the next `PIECE` bytes.
    fn index_piece(&mut self) {
        self.index.extend(&self.data, PIECE, None);
    }
}

/// Bytes whose lines are counted when a document is made: a document this
/// size or smaller is counted whole, in a few milliseconds.
const FIRST: usize = 16 << 20;

/// Bytes whose lines are counted at a time after that: around a
/// millisecond's work when the file is in memory.
const PIECE: usize = 4 << 20;

/// Lines indexed in this many: the start of every `STRIDE`th line is kept,
/// and a line between two is found by scanning from the one before it.
const STRIDE: usize = 1024;

/// Where a document's lines start, in about one byte per hundred lines:
/// only every `STRIDE`th start is kept. A line between two is found by
/// scanning for line breaks from the one before it, at most `STRIDE - 1`
/// lines, and the last line found is remembered, so reading lines in
/// order costs no more than reading the text.
struct LineIndex {
    /// The start of line `k × STRIDE`, for each `k`.
    marks: Vec<usize>,
    /// How many lines there are: always at least one.
    count: usize,
    /// Where the last line starts.
    last: usize,
    /// A hash of every line's start, to tell whether a file that grew
    /// still has the lines it had.
    hash: u64,
    /// A line and where it starts, found last.
    cursor: std::cell::Cell<(usize, usize)>,
    /// How many bytes have been looked through for line breaks.
    scanned: usize,
    /// Whether they all have.
    done: bool,
}

impl LineIndex {
    /// The index of an empty document: one line, starting at 0.
    fn new() -> Self {
        LineIndex {
            marks: vec![0],
            count: 1,
            last: 0,
            hash: mix(0, 0),
            cursor: std::cell::Cell::new((0, 0)),
            scanned: 0,
            done: false,
        }
    }

    /// The document grew at the end: look through the rest of it. A line
    /// break at the old end started no line there, so the last line is
    /// looked at again.
    fn grew(&mut self) {
        self.scanned = self.last;
        self.done = false;
    }

    /// Counts the lines in the next `budget` bytes of `data` not yet looked
    /// through. Returns the hash as it was when `watch` lines were counted,
    /// if that many were.
    fn extend(&mut self, data: &Data, budget: usize, watch: Option<usize>) -> Option<u64> {
        let len = data.len();
        let from = self.scanned.min(len);
        let end = from.saturating_add(budget).min(len);
        let mut seen = (watch == Some(self.count)).then_some(self.hash);
        data.walk(from..end, false, |at, piece| {
            for p in memchr::memchr_iter(b'\n', piece) {
                let start = at + p + 1;
                if start >= len {
                    break;
                }
                if self.count.is_multiple_of(STRIDE) {
                    self.marks.push(start);
                }
                self.count += 1;
                self.last = start;
                self.hash = mix(self.hash, start);
                if watch == Some(self.count) {
                    seen = Some(self.hash);
                }
            }
            false
        });
        self.scanned = end;
        self.done = end == len;
        seen
    }

    /// Where line `i` starts.
    fn start(&self, data: &Data, i: usize) -> usize {
        if i + 1 >= self.count {
            return if i + 1 == self.count {
                self.last
            } else {
                data.len()
            };
        }
        let mark = i / STRIDE * STRIDE;
        let (line, pos) = match self.cursor.get() {
            (line, pos) if line <= i && line >= mark => (line, pos),
            _ => (mark, self.marks[i / STRIDE]),
        };
        let start = match i - line {
            0 => pos,
            n => data.nth_break(pos, n - 1).map_or(data.len(), |p| p + 1),
        };
        self.cursor.set((i, start));
        start
    }

    /// The line byte `off` is in. A line break belongs to the line it ends.
    fn line_of(&self, data: &Data, off: usize) -> usize {
        let k = self.marks.partition_point(|&m| m <= off).saturating_sub(1);
        let (from, len) = (self.marks[k], data.len());
        let breaks = data.count_breaks(from.min(len)..off.min(len));
        (k * STRIDE + breaks).min(self.count - 1)
    }
}

/// Adds a line start to a hash of line starts.
fn mix(hash: u64, start: usize) -> u64 {
    (hash.rotate_left(5) ^ start as u64).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95)
}

/// Smallest file that gets memory-mapped. On Windows a mapped file can't be
/// truncated or replaced by other processes (editors saving, log rotation), so
/// only files too big to comfortably copy into memory are mapped there.
#[cfg(windows)]
const MAP_THRESHOLD: u64 = 64 * 1024 * 1024;
#[cfg(not(windows))]
const MAP_THRESHOLD: u64 = 1;

fn load(path: &Path) -> io::Result<Data> {
    let mut f = File::open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.len() < MAP_THRESHOLD {
        // Pipes, devices, and empty files can't (or needn't) be mapped, and
        // on Windows neither are files below the threshold.
        let mut v = Vec::new();
        f.read_to_end(&mut v)?;
        return Ok(Data::Owned(v));
    }
    // SAFETY: the mapping is read-only. If another process truncates the file
    // while it is mapped, reads past the new end may fault; this is the same
    // trade-off every mmap-based pager makes. (On Windows the OS refuses the
    // truncation instead, which is why small files aren't mapped there.)
    let m = unsafe { Mmap::map(&f)? };
    Ok(Data::Mapped(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(s: &str) -> Document {
        Document::from_bytes("t", s.as_bytes().to_vec())
    }

    #[test]
    fn empty_file_has_one_empty_line() {
        let d = doc("");
        assert_eq!(d.line_count(), 1);
        assert_eq!((d.line(0).0, &*d.line(0).1), (0, &b""[..]));
    }

    #[test]
    fn trailing_newline_does_not_add_a_line() {
        let d = doc("a\nb\n");
        assert_eq!(d.line_count(), 2);
        assert_eq!((d.line(1).0, &*d.line(1).1), (2, &b"b"[..]));
    }

    #[test]
    fn crlf_is_stripped() {
        let d = doc("one\r\ntwo\r\n");
        assert_eq!(&*d.line(0).1, b"one");
        assert_eq!(&*d.line(1).1, b"two");
    }

    #[test]
    fn no_trailing_newline() {
        let d = doc("a\nbc");
        assert_eq!(d.line_count(), 2);
        assert_eq!(&*d.line(1).1, b"bc");
        assert_eq!(d.line_of_offset(3), 1);
        assert_eq!(d.line_of_offset(1), 0);
    }

    #[test]
    fn line_bounds_include_terminators() {
        let d = doc("ab\r\ncd\nef");
        assert_eq!((d.line_start(1), d.line_end(1)), (4, 7));
        assert_eq!(d.line_end(0), 4, "line_end includes the CRLF");
        assert_eq!(d.line_end(2), d.len());
        // The newline byte itself belongs to the line it ends.
        assert_eq!(d.line_of_offset(6), 1);
        assert_eq!(d.line_of_offset(7), 2);
        assert_eq!(d.line_of_offset(d.len() + 10), 2);
    }

    #[test]
    fn lone_cr_is_kept_and_empty_lines_count() {
        let d = doc("\r\n\n\rx\n");
        assert_eq!(d.line_count(), 3);
        assert_eq!(&*d.line(0).1, b"");
        assert_eq!(&*d.line(1).1, b"");
        assert_eq!(
            &*d.line(2).1,
            b"\rx",
            "only a CR right before LF is stripped"
        );
    }

    /// Every line's start, found the simple way.
    fn all_starts(data: &[u8]) -> Vec<usize> {
        std::iter::once(0)
            .chain(
                memchr::memchr_iter(b'\n', data)
                    .map(|p| p + 1)
                    .filter(|&s| s < data.len()),
            )
            .collect()
    }

    /// Lines of 0 to 9 characters, some ending in CRLF and some empty, over
    /// several strides.
    fn many_lines(n: usize, trailing_newline: bool) -> Vec<u8> {
        let mut v = Vec::new();
        for i in 0..n {
            v.extend(std::iter::repeat_n(b'a' + (i % 26) as u8, i * 7 % 10));
            v.extend_from_slice(if i % 5 == 0 { b"\r\n" } else { b"\n" });
        }
        if !trailing_newline {
            v.extend_from_slice(b"end");
        }
        v
    }

    /// Checks every way of finding lines against the full list of starts.
    fn check_against_full_index(d: &Document) {
        let data = &*d.all();
        let starts = all_starts(data);
        assert_eq!(d.line_count(), starts.len());
        let expect = |i: usize| {
            let end = starts.get(i + 1).map_or(
                if data.last() == Some(&b'\n') {
                    data.len() - 1
                } else {
                    data.len()
                },
                |&n| n - 1,
            );
            let end = if end > starts[i] && data[end - 1] == b'\r' {
                end - 1
            } else {
                end
            };
            (starts[i], &data[starts[i]..end])
        };
        // In order, backwards, and jumping about.
        let n = starts.len();
        let jumps = (0..n).map(|i| i * 7919 % n);
        for i in (0..n).chain((0..n).rev()).chain(jumps) {
            assert_eq!((d.line(i).0, &*d.line(i).1), expect(i), "line {i}");
            assert_eq!(d.line_start(i), starts[i], "start of line {i}");
            assert_eq!(
                d.line_end(i),
                starts.get(i + 1).copied().unwrap_or(data.len()),
                "end of line {i}"
            );
        }
        let mut seen = Vec::new();
        d.each_line(|i, text| {
            seen.push((i, text.to_vec()));
            true
        });
        assert_eq!(seen.len(), n);
        for (i, text) in seen {
            assert_eq!(text, expect(i).1, "each_line {i}");
        }
        let mut first = 0;
        d.each_line(|_, _| {
            first += 1;
            false
        });
        assert_eq!(first, 1, "stops when told");
        for off in (0..=data.len() + 2).step_by(3) {
            assert_eq!(
                d.line_of_offset(off),
                starts.partition_point(|&s| s <= off) - 1,
                "line at byte {off}"
            );
        }
    }

    #[test]
    fn the_sparse_index_finds_every_line() {
        for n in [1, STRIDE - 1, STRIDE, STRIDE + 1, 3 * STRIDE + 17] {
            for trailing in [true, false] {
                check_against_full_index(&Document::from_bytes("t", many_lines(n, trailing)));
            }
        }
    }

    fn bgzip_doc(text: &[u8], block: usize) -> Document {
        let packed = crate::bgzf::tests::bgzip(text, block);
        Document::from_bgzf(
            "t.gz",
            crate::bgzf::Bgzf::new(crate::bgzf::Packed::Owned(packed), &mut |_| false).unwrap(),
        )
    }

    #[test]
    fn bgzip_documents_find_lines_as_others_do() {
        for n in [1, STRIDE + 1, 3 * STRIDE + 17] {
            for trailing in [true, false] {
                // Blocks smaller than a line, about the size of the
                // window, and as large as bgzip makes them.
                for block in [1000, 0xff00] {
                    check_against_full_index(&bgzip_doc(&many_lines(n, trailing), block));
                }
            }
        }
        // Blocks smaller than a line.
        check_against_full_index(&bgzip_doc(&many_lines(60, false), 3));
        // A CRLF split between blocks.
        let d = bgzip_doc(b"one\r\ntwo\r\n", 4);
        assert_eq!((&*d.line(0).1, &*d.line(1).1), (&b"one"[..], &b"two"[..]));
        let mut out = Vec::new();
        d.copy_to(&mut out).unwrap();
        assert_eq!(out, b"one\r\ntwo\r\n");
        assert!(bgzip_doc(b"\x1b[1mbold\x1b[0m\n", 3).has_ansi());
        assert!(bgzip_doc(b"ELF\0\x01", 2).looks_binary());
    }

    #[test]
    fn large_bgzip_documents_are_counted_without_filling_the_cache() {
        let text = many_lines(5_000_000, true);
        let starts = all_starts(&text);
        let mut d = bgzip_doc(&text, 0xff00);
        assert!(!d.indexed() && d.indexed_bytes() == FIRST);
        while !d.index_for(std::time::Duration::from_millis(20)) {}
        assert_eq!(d.line_count(), starts.len());
        for i in (0..starts.len()).step_by(99_991).chain([starts.len() - 1]) {
            assert_eq!(d.line_start(i), starts[i], "line {i}");
        }
        let near = d.line_of_offset(text.len() / 2);
        assert_eq!(near, starts.partition_point(|&s| s <= text.len() / 2) - 1);
    }

    #[test]
    fn large_documents_are_counted_a_piece_at_a_time() {
        let text = many_lines(5_000_000, true);
        assert!(text.len() > FIRST + 2 * PIECE);
        let starts = all_starts(&text);
        let mut d = Document::from_bytes("t", text.clone());
        assert!(!d.indexed() && d.indexed_bytes() == FIRST);
        let counted = d.line_count();
        assert!(counted > 1000 && counted < starts.len());
        // The last line counted ends at its own line break, not at the end
        // of the bytes.
        let last = counted - 1;
        let end = memchr::memchr(b'\n', &text[starts[last]..]).unwrap() + starts[last];
        assert_eq!(d.line_end(last), end + 1);
        assert_eq!(
            d.line(last).1,
            text[starts[last]..end]
                .strip_suffix(b"\r")
                .unwrap_or(&text[starts[last]..end])
        );

        // Counting on: to a line, to a byte, and stopped.
        assert!(d.index_lines(counted + 5000, &mut |_| false));
        assert!(d.line_count() >= counted + 5000 && !d.indexed());
        assert!(!d.index_lines(usize::MAX, &mut |_| true), "stopped at once");
        let off = text.len() - 100;
        assert!(d.index_to(off, &mut |_| false));
        assert_eq!(
            d.line_of_offset(off),
            starts.partition_point(|&s| s <= off) - 1
        );

        // Bit by bit until done: then it's as if counted at once.
        while !d.index_for(std::time::Duration::from_millis(2)) {}
        assert_eq!(d.line_count(), starts.len());
        for i in (0..starts.len()).step_by(997).chain([starts.len() - 1]) {
            assert_eq!(d.line_start(i), starts[i], "line {i}");
        }
    }

    #[test]
    fn a_grown_index_looks_at_its_last_line_again() {
        // A huge file that grew (past VERIFY_LIMIT) counts on from its last
        // line: the line break that ended the old bytes starts a line now.
        let mut idx = LineIndex::new();
        idx.extend(&Data::Owned(b"a\n".to_vec()), usize::MAX, None);
        assert_eq!((idx.count, idx.done), (1, true));
        idx.grew();
        let data = Data::Owned(b"a\nb\nc".to_vec());
        idx.extend(&data, usize::MAX, None);
        assert_eq!((idx.count, idx.done), (3, true));
        assert_eq!((idx.start(&data, 1), idx.start(&data, 2)), (2, 4));
    }

    #[test]
    fn reload_appends_across_index_marks() {
        let path = std::env::temp_dir().join(format!("lyst-doc-marks-{}.txt", std::process::id()));
        let text = many_lines(STRIDE + 10, false);
        std::fs::write(&path, &text).unwrap();
        let mut d = Document::open(&path).unwrap();
        d.line(STRIDE + 3);
        let mut more = text.clone();
        more.extend(many_lines(2 * STRIDE, true));
        std::fs::write(&path, &more).unwrap();
        assert_eq!(d.reload().unwrap(), Reload::Appended);
        check_against_full_index(&d);

        // A line break moved before the last mark: not an append.
        let mut moved = more.clone();
        let nl = memchr::memchr(b'\n', &moved[100..]).unwrap() + 100;
        moved[nl] = b'x';
        moved.extend_from_slice(b"\nmore\n");
        std::fs::write(&path, &moved).unwrap();
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        check_against_full_index(&d);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn binary_and_ansi_detection() {
        assert!(!doc("plain text\n").looks_binary());
        assert!(Document::from_bytes("t", b"ELF\0\x01\x02".to_vec()).looks_binary());
        let colored = Document::from_bytes("t", b"\x1b[31mred\x1b[0m\0".to_vec());
        assert!(colored.has_ansi());
        assert!(!colored.looks_binary(), "ANSI output wins over a stray NUL");
        // A NUL past the sniffing window doesn't count.
        let mut late = vec![b'a'; 9000];
        late.push(0);
        assert!(!Document::from_bytes("t", late).looks_binary());
    }

    /// Writes `s` to `path` and moves its modification time on, so a rewrite
    /// is noticed even within the file system's timestamp resolution.
    fn write(path: &Path, s: &str, tick: u64) {
        std::fs::write(path, s).unwrap();
        let t =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + tick);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn reload_handles_append_truncate_and_no_change() {
        let path = std::env::temp_dir().join(format!("lyst-doc-reload-{}.txt", std::process::id()));
        write(&path, "a\nb", 0);
        let mut d = Document::open(&path).unwrap();
        assert_eq!(d.line_count(), 2);
        assert_eq!(d.reload().unwrap(), Reload::Unchanged);

        // Appending continues the unterminated last line.
        write(&path, "a\nbc\nd\n", 1);
        assert_eq!(d.reload().unwrap(), Reload::Appended);
        assert_eq!(d.line_count(), 3);
        assert_eq!(&*d.line(1).1, b"bc");
        assert_eq!(&*d.line(2).1, b"d");

        // Shrinking rebuilds the index from scratch.
        write(&path, "z", 2);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!(d.line_count(), 1);
        assert_eq!(&*d.line(0).1, b"z");

        // In-memory documents never reload.
        assert_eq!(doc("x").reload().unwrap(), Reload::Unchanged);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reload_notices_rewrites_that_keep_or_grow_the_size() {
        let path =
            std::env::temp_dir().join(format!("lyst-doc-rewrite-{}.txt", std::process::id()));
        write(&path, "one\ntwo\n", 0);
        let mut d = Document::open(&path).unwrap();

        // Same size, different bytes.
        write(&path, "uno\ndos\n", 1);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!((&*d.line(0).1, &*d.line(1).1), (&b"uno"[..], &b"dos"[..]));

        // Longer, but not an append: the old line starts must not be reused.
        write(&path, "a much longer first line\nb\nc\n", 2);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!(d.line_count(), 3);
        assert_eq!(&*d.line(0).1, b"a much longer first line");
        assert_eq!(&*d.line(2).1, b"c");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reload_notices_a_line_break_changed_in_the_middle() {
        let path = std::env::temp_dir().join(format!("lyst-doc-middle-{}.txt", std::process::id()));
        let mut text = "x".repeat(600);
        text.insert(300, '\n');
        write(&path, &format!("{text}\n"), 0);
        let mut d = Document::open(&path).unwrap();
        assert_eq!(d.line_count(), 2);
        // The line break moves, outside the sampled ends, and the file grows.
        let mut moved = "x".repeat(600);
        moved.insert(400, '\n');
        write(&path, &format!("{moved}\nmore\n"), 1);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!(d.line_count(), 3);
        assert_eq!(d.line(0).1.len(), 400);
        assert_eq!(d.line(1).1.len(), 200);
        assert_eq!(&*d.line(2).1, b"more");
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn reload_notices_a_rotated_file() {
        let dir = std::env::temp_dir().join(format!("lyst-doc-rotate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("log");
        write(&path, "old\n", 0);
        let mut d = Document::open(&path).unwrap();
        // Rotation: the file is renamed away and a new one takes its name,
        // starting with the same bytes and the same timestamp.
        std::fs::rename(&path, dir.join("log.1")).unwrap();
        write(&path, "old\nnew\n", 0);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!(d.line_count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_empty_file_and_missing_file() {
        let path = std::env::temp_dir().join(format!("lyst-doc-empty-{}.txt", std::process::id()));
        std::fs::write(&path, "").unwrap();
        let d = Document::open(&path).unwrap();
        assert_eq!((d.len(), d.line_count()), (0, 1));
        let _ = std::fs::remove_file(&path);
        assert!(Document::open(&path).is_err());
    }
}
