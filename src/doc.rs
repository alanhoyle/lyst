//! File loading and line indexing.

use memmap2::Mmap;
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
}

fn slice(d: &Data) -> &[u8] {
    match d {
        Data::Mapped(m) => &m[..],
        Data::MappedRange(m, r) => &m[r.clone()],
        Data::Owned(v) => v,
        Data::Shared(b) => b,
    }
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
        };
        d.index_from(0);
        d.stamp = std::fs::metadata(path).ok().map(|m| Stamp::new(&m, d.bytes()));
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
        };
        d.index_from(0);
        d
    }

    /// Bytes shared with something else that holds them (a decompressed
    /// file that might have been an archive).
    pub fn from_shared(name: impl Into<String>, bytes: std::sync::Arc<[u8]>) -> Self {
        let mut d = Document::from_bytes(name, Vec::new());
        d.data = Data::Shared(bytes);
        d.index_from(0);
        d
    }

    /// A table converted from a data file.
    pub fn from_table(name: impl Into<String>, t: &crate::data::Table) -> Self {
        let mut d = Document::from_bytes(name, Vec::new());
        d.data = Data::Shared(t.text.clone());
        d.index = LineIndex::new();
        d.index_from(0);
        d.table = Some((t.format.unwrap_or_else(|| crate::table::Format::data(t.label)), t.about.clone()));
        d.note = t.note.clone();
        d
    }

    /// Bytes `start..start + len` of the file at `path`, as a document of
    /// their own (a file inside a tar). It isn't reloaded or followed.
    pub fn open_range(name: impl Into<String>, path: &Path, start: u64, len: u64) -> io::Result<Self> {
        let mut f = File::open(path)?;
        let file_len = f.metadata()?.len();
        let end = start.checked_add(len).filter(|&e| e <= file_len);
        let end = end.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the archive is cut short"))?;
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
        let mut d = Document { name: name.into(), filter: None, archive: None, table: None, note: None, compressed: None, path: None, data, index: LineIndex::new(), stamp: None };
        d.index_from(0);
        Ok(d)
    }

    pub fn bytes(&self) -> &[u8] {
        slice(&self.data)
    }

    pub fn len(&self) -> usize {
        self.bytes().len()
    }

    pub fn line_count(&self) -> usize {
        self.index.count
    }

    /// Returns `(start_offset, content)` for line `i`, without the line terminator.
    pub fn line(&self, i: usize) -> (usize, &[u8]) {
        let data = self.bytes();
        let start = self.index.start(data, i);
        let mut end = if i + 1 < self.index.count {
            // The next line starts after this one's newline: remember it, so
            // reading lines in order never scans back.
            let nl = start + memchr::memchr(b'\n', &data[start..]).unwrap_or(data.len() - start);
            self.index.cursor.set((i + 1, nl + 1));
            nl
        } else if data.last() == Some(&b'\n') {
            data.len() - 1
        } else {
            data.len()
        };
        if end > start && data[end - 1] == b'\r' {
            end -= 1;
        }
        (start, &data[start..end])
    }

    pub fn line_start(&self, i: usize) -> usize {
        self.index.start(self.bytes(), i)
    }

    /// Offset one past the end of line `i`, including its terminator.
    pub fn line_end(&self, i: usize) -> usize {
        if i + 1 < self.index.count { self.index.start(self.bytes(), i + 1) } else { self.len() }
    }

    /// Index of the line containing byte `off`.
    pub fn line_of_offset(&self, off: usize) -> usize {
        self.index.line_of(self.bytes(), off)
    }

    pub fn filtered(mut self, filter: Option<String>) -> Self {
        self.filter = filter;
        self
    }

    /// True if the start of the file contains ANSI escape sequences (CSI).
    pub fn has_ansi(&self) -> bool {
        let d = self.bytes();
        memchr::memmem::find(&d[..d.len().min(64 * 1024)], b"\x1b[").is_some()
    }

    /// Heuristic: a NUL byte near the start means this is binary.
    pub fn looks_binary(&self) -> bool {
        if self.has_ansi() {
            return false;
        }
        let d = self.bytes();
        memchr::memchr(0, &d[..d.len().min(8192)]).is_some()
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
        let same_ends = stamp.appended_to(&meta, slice(&data));
        self.data = data;
        self.stamp = Some(Stamp::new(&meta, self.bytes()));
        if same_ends && self.len() > VERIFY_LIMIT {
            // Too big to re-index on every change: trust the samples, keep
            // the line starts and rescan from the last one.
            let last = self.index.last;
            self.index_from(last);
            return Ok(Reload::Appended);
        }
        // Index afresh. It was an append only if every old line start is
        // still one (a line break changed in the middle means it wasn't):
        // the same first lines, starting at the same places.
        let old = std::mem::replace(&mut self.index, LineIndex::new());
        let prefix = self.index.extend(slice(&self.data), 0, Some(old.count));
        Ok(if same_ends && prefix == Some(old.hash) { Reload::Appended } else { Reload::Replaced })
    }

    /// Indexes the lines after the one starting at `start`, the last
    /// indexed.
    fn index_from(&mut self, start: usize) {
        self.index.extend(slice(&self.data), start, None);
    }
}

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
}

impl LineIndex {
    /// The index of an empty document: one line, starting at 0.
    fn new() -> Self {
        LineIndex { marks: vec![0], count: 1, last: 0, hash: mix(0, 0), cursor: std::cell::Cell::new((0, 0)) }
    }

    /// Indexes the lines of `data` after the one starting at `from`, the
    /// last indexed. Returns the hash as it was when `watch` lines were
    /// indexed, if that many were.
    fn extend(&mut self, data: &[u8], from: usize, watch: Option<usize>) -> Option<u64> {
        let len = data.len();
        let mut seen = (watch == Some(self.count)).then_some(self.hash);
        for p in memchr::memchr_iter(b'\n', &data[from..]) {
            let start = from + p + 1;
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
        seen
    }

    /// Where line `i` starts.
    fn start(&self, data: &[u8], i: usize) -> usize {
        if i + 1 >= self.count {
            return if i + 1 == self.count { self.last } else { data.len() };
        }
        let mark = i / STRIDE * STRIDE;
        let (line, pos) = match self.cursor.get() {
            (line, pos) if line <= i && line >= mark => (line, pos),
            _ => (mark, self.marks[i / STRIDE]),
        };
        let start = match i - line {
            0 => pos,
            n => memchr::memchr_iter(b'\n', &data[pos..]).nth(n - 1).map_or(data.len(), |p| pos + p + 1),
        };
        self.cursor.set((i, start));
        start
    }

    /// The line byte `off` is in. A line break belongs to the line it ends.
    fn line_of(&self, data: &[u8], off: usize) -> usize {
        let k = self.marks.partition_point(|&m| m <= off).saturating_sub(1);
        let from = self.marks[k];
        let breaks = memchr::memchr_iter(b'\n', &data[from.min(data.len())..off.min(data.len())]).count();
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
        assert_eq!(d.line(0), (0, &b""[..]));
    }

    #[test]
    fn trailing_newline_does_not_add_a_line() {
        let d = doc("a\nb\n");
        assert_eq!(d.line_count(), 2);
        assert_eq!(d.line(1), (2, &b"b"[..]));
    }

    #[test]
    fn crlf_is_stripped() {
        let d = doc("one\r\ntwo\r\n");
        assert_eq!(d.line(0).1, b"one");
        assert_eq!(d.line(1).1, b"two");
    }

    #[test]
    fn no_trailing_newline() {
        let d = doc("a\nbc");
        assert_eq!(d.line_count(), 2);
        assert_eq!(d.line(1).1, b"bc");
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
        assert_eq!(d.line(0).1, b"");
        assert_eq!(d.line(1).1, b"");
        assert_eq!(d.line(2).1, b"\rx", "only a CR right before LF is stripped");
    }

    /// Every line's start, found the simple way.
    fn all_starts(data: &[u8]) -> Vec<usize> {
        std::iter::once(0).chain(memchr::memchr_iter(b'\n', data).map(|p| p + 1).filter(|&s| s < data.len())).collect()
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
        let data = d.bytes();
        let starts = all_starts(data);
        assert_eq!(d.line_count(), starts.len());
        let expect = |i: usize| {
            let end = starts.get(i + 1).map_or(if data.last() == Some(&b'\n') { data.len() - 1 } else { data.len() }, |&n| n - 1);
            let end = if end > starts[i] && data[end - 1] == b'\r' { end - 1 } else { end };
            (starts[i], &data[starts[i]..end])
        };
        // In order, backwards, and jumping about.
        let n = starts.len();
        let jumps = (0..n).map(|i| i * 7919 % n);
        for i in (0..n).chain((0..n).rev()).chain(jumps) {
            assert_eq!(d.line(i), expect(i), "line {i}");
            assert_eq!(d.line_start(i), starts[i], "start of line {i}");
            assert_eq!(d.line_end(i), starts.get(i + 1).copied().unwrap_or(data.len()), "end of line {i}");
        }
        for off in (0..=data.len() + 2).step_by(3) {
            assert_eq!(d.line_of_offset(off), starts.partition_point(|&s| s <= off) - 1, "line at byte {off}");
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
        let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + tick);
        File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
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
        assert_eq!(d.line(1).1, b"bc");
        assert_eq!(d.line(2).1, b"d");

        // Shrinking rebuilds the index from scratch.
        write(&path, "z", 2);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!(d.line_count(), 1);
        assert_eq!(d.line(0).1, b"z");

        // In-memory documents never reload.
        assert_eq!(doc("x").reload().unwrap(), Reload::Unchanged);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reload_notices_rewrites_that_keep_or_grow_the_size() {
        let path = std::env::temp_dir().join(format!("lyst-doc-rewrite-{}.txt", std::process::id()));
        write(&path, "one\ntwo\n", 0);
        let mut d = Document::open(&path).unwrap();

        // Same size, different bytes.
        write(&path, "uno\ndos\n", 1);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!((d.line(0).1, d.line(1).1), (&b"uno"[..], &b"dos"[..]));

        // Longer, but not an append: the old line starts must not be reused.
        write(&path, "a much longer first line\nb\nc\n", 2);
        assert_eq!(d.reload().unwrap(), Reload::Replaced);
        assert_eq!(d.line_count(), 3);
        assert_eq!(d.line(0).1, b"a much longer first line");
        assert_eq!(d.line(2).1, b"c");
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
        assert_eq!(d.line(2).1, b"more");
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
