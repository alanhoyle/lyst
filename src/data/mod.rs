//! Data files shown as tables: spreadsheets (xlsx, xls, xlsb, ods), NumPy
//! arrays (.npy, .npz), saved R objects (.rds, .RData), BAM and BCF (as
//! the SAM and VCF text they hold), and images, audio and video (as their
//! metadata).
//!
//! Each is recognized by its contents and converted to tab-separated text
//! with a header row, which table view shows. A file holding several
//! tables (a workbook's sheets, an .npz's arrays, an .RData's objects, an R
//! list) is shown as a listing of them first, like an archive's contents:
//! it's an `archive::Index` whose entries are the parts.

pub mod hts;
pub mod media;
pub mod npy;
pub mod rdata;
pub mod sheets;

use crate::archive::{self, Contents, Entry, Index, Origin};
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Most text a table is converted to; longer ones are cut off by rows. A
/// preview converts less (`job::Limits`).
pub const MAX_TEXT: usize = 256 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Book {
    Xlsx,
    Xlsb,
    Xls,
    Ods,
}

impl Book {
    pub fn label(self) -> &'static str {
        match self {
            Book::Xlsx => "xlsx",
            Book::Xlsb => "xlsb",
            Book::Xls => "xls",
            Book::Ods => "ods",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Book(Book),
    Npy,
    Npz,
    /// A saved R object or workspace, possibly compressed.
    R,
    /// Binary alignments, shown as SAM.
    Bam,
    /// Binary variant calls, shown as VCF.
    Bcf,
    /// An image, audio or video file, shown as its metadata.
    Media(media::Media),
}

/// The parts of a data file listed, when they're kept in memory.
#[derive(Debug, Default)]
pub enum Parts {
    #[default]
    None,
    /// A workbook's sheets, converted when it was listed.
    Sheets(Vec<Result<Arc<Table>, String>>),
    /// R objects: a workspace's, or a list's elements.
    R(Vec<Arc<rdata::Obj>>),
}

/// A table converted to text.
#[derive(Debug)]
pub struct Table {
    /// Tab-separated, the first line naming the columns.
    pub text: Arc<[u8]>,
    /// Format label for table view: "spreadsheet", "NumPy", "R".
    pub label: &'static str,
    /// What it is, for the info page: "R data.frame: 150 rows × 5 columns".
    pub about: String,
    /// Rows shown, not counting the header, and the most columns in one.
    pub rows: usize,
    pub cols: usize,
    /// How table view lays it out, if not as plain tab-separated text
    /// with a header row: BAM as SAM, say.
    pub format: Option<crate::table::Format>,
    /// Why it isn't all there: cut off for size, or read until damage.
    pub note: Option<String>,
}

/// Recognizes a data file from its contents, whatever its name.
pub fn detect(origin: &Origin) -> Option<Kind> {
    let mut r = origin.reader().ok()?;
    let head = read_up_to(&mut r, 512);
    if head.starts_with(b"\x93NUMPY") {
        return Some(Kind::Npy);
    }
    if let Some(k) = hts::detect(origin, &head) {
        return Some(k);
    }
    if head.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        // An OLE compound file: Excel 97-2003, or Word, Outlook, ... Which
        // shows when it's read; if it isn't a workbook it's shown as is.
        return Some(Kind::Book(Book::Xls));
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return zip_kind(origin);
    }
    if rdata::is_r(origin, &head) {
        return Some(Kind::R);
    }
    media::detect(&head).map(Kind::Media)
}

/// Whether the first bytes of a file might be a data file `detect` takes,
/// to decide whether a file taken out of an archive is worth checking.
pub fn might_be(head: &[u8]) -> bool {
    head.starts_with(b"\x93NUMPY")
        || head.starts_with(b"BAM\x01")
        || head.starts_with(b"BCF\x02")
        || head.starts_with(&[0xd0, 0xcf, 0x11, 0xe0])
        || head.starts_with(b"PK")
        || rdata::might_be(head)
        || media::detect(head).is_some()
}

/// What a zip holds: a workbook, NumPy arrays, or anything else (None).
fn zip_kind(origin: &Origin) -> Option<Kind> {
    let mut zip = zip::ZipArchive::new(origin.reader().ok()?).ok()?;
    // Some writers use Windows separators in part names.
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.replace('\\', "/")))
        .collect();
    if names.iter().any(|n| n == "xl/workbook.xml") {
        return Some(Kind::Book(Book::Xlsx));
    }
    if names.iter().any(|n| n == "xl/workbook.bin") {
        return Some(Kind::Book(Book::Xlsb));
    }
    // A workbook whose parts are named otherwise says what it is here.
    if let Ok(mut f) = zip.by_name("[Content_Types].xml") {
        let types = String::from_utf8_lossy(&read_up_to(&mut f, 64 << 10)).into_owned();
        if types.contains("ms-excel.sheet.binary.macroEnabled.main") {
            return Some(Kind::Book(Book::Xlsb));
        }
        let main = [
            "spreadsheetml.sheet.main+xml",
            "spreadsheetml.template.main+xml",
            "ms-excel.sheet.macroEnabled.main+xml",
        ];
        if main.iter().any(|m| types.contains(m)) {
            return Some(Kind::Book(Book::Xlsx));
        }
    }
    if let Ok(mut f) = zip.by_name("mimetype") {
        let mime = read_up_to(&mut f, 100);
        if mime.starts_with(b"application/vnd.oasis.opendocument.spreadsheet") {
            return Some(Kind::Book(Book::Ods));
        }
        return None;
    }
    let files: Vec<&String> = names.iter().filter(|n| !n.ends_with('/')).collect();
    (!files.is_empty() && files.iter().all(|n| n.ends_with(".npy"))).then_some(Kind::Npz)
}

/// Reads a data file: a table, or a listing of its parts. Stops with an
/// `Interrupted` error once `cancel` is set.
pub fn load(origin: &Origin, kind: Kind, name: &str, cancel: &AtomicBool) -> io::Result<Contents> {
    let result = contained(|| match kind {
        Kind::Book(b) => sheets::load(origin, b, cancel),
        Kind::Npy => npy::load(origin, name, cancel),
        Kind::Npz => npy::load_npz(origin, cancel),
        Kind::R => rdata::load(origin, cancel),
        Kind::Bam | Kind::Bcf => hts::load(origin, kind, cancel),
        Kind::Media(m) => media::load(origin, m),
    });
    if cancel.load(Relaxed) {
        return Err(canceled());
    }
    result
}

/// Opens a part listed in `index`.
pub fn open(index: &Index, e: &Entry, cancel: &AtomicBool) -> io::Result<Contents> {
    let result = contained(|| open_part(index, e, cancel));
    if cancel.load(Relaxed) {
        return Err(canceled());
    }
    result
}

fn open_part(index: &Index, e: &Entry, cancel: &AtomicBool) -> io::Result<Contents> {
    let missing = || {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} isn't in the file", e.name),
        )
    };
    match (&index.parts, index.kind) {
        (Parts::Sheets(sheets), _) => match sheets.get(e.seq) {
            Some(Ok(t)) => Ok(Contents::Table(t.clone())),
            Some(Err(m)) => Err(io::Error::new(io::ErrorKind::InvalidData, m.clone())),
            None => Err(missing()),
        },
        (Parts::R(objs), _) => {
            let obj = objs.get(e.seq).ok_or_else(missing)?;
            Ok(rdata::contents(obj, &e.name, &index.origin))
        }
        (Parts::None, archive::Kind::Data(Kind::Npz)) => npy::open_npz(&index.origin, e, cancel),
        _ => Err(missing()),
    }
}

thread_local! {
    static CONTAINED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// True while a reader runs whose panics are caught, so the panic hook
/// leaves the screen alone.
pub fn panic_contained() -> bool {
    CONTAINED.with(|c| c.get())
}

/// Runs a reader, turning a panic in it (calamine has a few on malformed
/// files) into an error.
pub(crate) fn contained<T>(f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let was = CONTAINED.with(|c| c.replace(true));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    CONTAINED.with(|c| c.set(was));
    r.unwrap_or_else(|_| {
        Err(invalid(
            "lyst couldn't read it (its reader failed on this file)",
        ))
    })
}

pub(crate) use crate::archive::canceled;

pub(crate) fn invalid(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.into())
}

pub(crate) fn read_up_to(r: &mut impl Read, n: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(n);
    let _ = r.take(n as u64).read_to_end(&mut v);
    v
}

/// Builds a table's text, a row at a time.
pub(crate) struct Builder {
    text: Vec<u8>,
    rows: usize,
    cols: usize,
    cut: bool,
}

impl Builder {
    pub fn new<S: AsRef<str>>(header: impl IntoIterator<Item = S>) -> Builder {
        let mut b = Builder {
            text: Vec::new(),
            rows: 0,
            cols: 0,
            cut: false,
        };
        b.line(header);
        b.rows = 0;
        b
    }

    /// Adds a row; false once the table is full, when it's cut off.
    pub fn row<S: AsRef<str>>(&mut self, cells: impl IntoIterator<Item = S>) -> bool {
        if self.text.len() > crate::job::limits().text {
            self.cut = true;
            return false;
        }
        self.line(cells);
        true
    }

    fn line<S: AsRef<str>>(&mut self, cells: impl IntoIterator<Item = S>) {
        let mut n = 0;
        for (i, c) in cells.into_iter().enumerate() {
            if i > 0 {
                self.text.push(b'\t');
            }
            archive::clean_into(&mut self.text, c.as_ref().as_bytes());
            n += 1;
        }
        self.text.push(b'\n');
        self.rows += 1;
        self.cols = self.cols.max(n);
    }

    /// The table, described as `what` with its size added.
    pub fn finish(self, label: &'static str, what: &str) -> Table {
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let mut about = format!(
            "{what}: {} × {}",
            plural(self.rows, "row"),
            plural(self.cols, "column")
        );
        let mut note = None;
        if self.cut {
            about += &format!(" (only the first {} are shown)", plural(self.rows, "row"));
            note = Some(format!(
                "Showing the first {}; the rest is too large to show",
                plural(self.rows, "row")
            ));
        }
        Table {
            text: self.text.into(),
            label,
            about,
            rows: self.rows,
            cols: self.cols,
            format: None,
            note,
        }
    }
}

/// A listing of a file's parts, in the same layout as an archive's.
pub(crate) struct Listing {
    summary: String,
    header: &'static str,
    text: Vec<u8>,
    entries: Vec<Entry>,
}

impl Listing {
    pub fn new(summary: String, header: &'static str) -> Listing {
        Listing {
            summary,
            header,
            text: Vec::new(),
            entries: Vec::new(),
        }
    }

    /// A row naming a part; its name is the last field.
    pub fn row(&mut self, fields: &[&str], name: &str) {
        for f in fields {
            archive::clean_into(&mut self.text, f.as_bytes());
            self.text.push(b'\t');
        }
        archive::clean_into(&mut self.text, name.as_bytes());
        self.text.push(b'\n');
        let seq = self.entries.len();
        self.entries.push(Entry::part(name, seq));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn finish(self, kind: Kind, origin: &Origin, parts: Parts) -> Contents {
        let mut text = format!("# {}\n{}\n", self.summary, self.header).into_bytes();
        text.extend_from_slice(&self.text);
        let index = Index {
            kind: archive::Kind::Data(kind),
            origin: origin.clone(),
            entries: self.entries,
            first_row: 2,
            parts,
        };
        Contents::Listing(text, index)
    }
}

pub(crate) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A number as a spreadsheet or R would show it: at most 15 significant
/// digits (so 0.1 + 0.2 shows as 0.3), with an exponent only when it's
/// very large or small.
pub(crate) fn number(x: f64) -> String {
    if !x.is_finite() {
        return if x.is_nan() {
            "NaN".into()
        } else if x > 0.0 {
            "Inf".into()
        } else {
            "-Inf".into()
        };
    }
    if x == 0.0 {
        return "0".into(); // and -0
    }
    let rounded: f64 = format!("{x:.14e}").parse().unwrap_or(x);
    let a = rounded.abs();
    if a != 0.0 && !(1e-5..1e16).contains(&a) {
        format!("{rounded:e}")
    } else {
        format!("{rounded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(number(0.1 + 0.2), "0.3");
        assert_eq!(number(5.0), "5");
        assert_eq!(number(-2.5), "-2.5");
        assert_eq!(number(1e300), "1e300");
        assert_eq!(number(1.5e-7), "1.5e-7");
        assert_eq!(number(123456789012.0), "123456789012");
        assert_eq!(number(f64::INFINITY), "Inf");
        assert_eq!(number(0.0), "0");
        assert_eq!(number(-0.0), "0");
    }

    #[test]
    fn builder_escapes_and_counts() {
        let mut b = Builder::new(["a", "b"]);
        b.row(["1", "x\ty"]);
        b.row(["2"]);
        let t = b.finish("R", "test");
        assert_eq!(&t.text[..], b"a\tb\n1\tx\\ty\n2\n");
        assert_eq!(t.about, "test: 2 rows × 2 columns");
    }
}
