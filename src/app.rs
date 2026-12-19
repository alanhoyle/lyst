//! Viewer state, key handling and rendering.

use crate::doc::{Document, Reload};
use crate::encoding::{self, AnsiStyle, Cell, CellKind, Encoding};
use crate::highlight::{self, DocHighlighter, HlConfig, Span};
use crate::rows::{self, Op};
use crate::scope::{Scope, SoundView};
use crate::search::{Match, Search};
use crate::table::{Format, RowKind, TCell, Table};
use crate::themepick::{Pick, ThemePicker};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use crossterm::style::{
    Attribute, Color, Print, SetAttribute, SetBackgroundColor, SetForegroundColor,
};
use crossterm::{cursor, queue, terminal};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use unicode_width::UnicodeWidthStr;

pub const HELP: &str = "\
lyst - a modern take on Vernon Buerg's LIST

MOVING AROUND
  Up / Down, j / k, Enter   scroll one line
  PgUp / PgDn, b / Space    scroll one page
  Home / End, g / G         top / bottom of file
  Left / Right              scroll sideways 8 columns (Shift: 40)
  L or :                    go to line  (123, 50%, or 0x1F00 offset)

SEARCHING
  F or /                    find forward
  \\                         find backward
  A or n                    find again, same direction
  N                         find again, opposite direction
  R                         toggle regex vs literal search
  In the prompt: Up/Down recall history, Ctrl-R toggles regex.
  Searches ignore case unless the pattern contains a capital letter.
  &                         show only lines matching a pattern (!pattern:
                            lines not matching); & then Enter shows all.
                            Line numbers stay those of the file.

DISPLAY
  w                         toggle line wrap
  H                         toggle hex dump
  I                         an image's picture, or its metadata table:
                            JPEG, PNG, GIF, WebP, TIFF, BMP and ICO open
                            as a picture, drawn two pixels a character
  E                         cycle encoding: UTF-8, CP437, Latin-1, 7-bit
  #                         toggle line numbers
  S                         toggle syntax highlighting
  K                         choose a highlighting theme: each is shown on a
                            line of code, and on this file as you move to
                            it; Enter keeps it, Esc goes back. Ctrl-S
                            saves it as the default
  C                         toggle ANSI color escapes (auto-detected)
  T                         follow mode: keep reading as the file grows
  D                         table view for delimited text; on by default for
                            CSV, TSV, VCF, SAM, BED and its kin, GTF/GFF,
                            PAF, PSL, .fai, MAF, .mtx and more (see
                            docs/reference.md). Left/Right select a column,
                            scrolling as needed, the status bar names it,
                            and S toggles colors
  < / >                     (table view) sort rows by the selected column
                            (Left/Right select one, highlighted in the
                            header), descending / ascending; numbers by value,
                            chr2 before chr10; again for file order
  P                         lay out JSON or XML, or show it as it is (minified
                            files are laid out on their own); in a table view,
                            pin the first column (on by default)

ARCHIVES, DATA AND COMPRESSED FILES
  gzip, bgzip, bzip2, xz and zstd files are decompressed (the first 1 GB;
  bgzip text, as tabix and bcftools use, is read in blocks, any size).
  zip, tar (also .tar.gz, .tar.bz2, .tar.xz, .tar.zst), RAR and 7z
  archives list their contents, and comic books (.cbz, .cbr, .cb7, .cbt)
  their pages and details; spreadsheets (xlsx, xls, xlsb, ods) their sheets; .npz
  files their arrays; .RData files and R lists their objects. A single
  sheet, array or R object is a table. BAM and BCF show as SAM and VCF;
  images, audio and video as a table of their metadata (EXIF, tags),
  with the waveform of MP3, FLAC, WAV, Ogg Vorbis and AAC sound above it.
  Up / Down, PgUp / PgDn    select an entry in the listing
  Enter or double-click     view it (an archive inside opens as a listing)
  PgDn / PgUp on a picture  the next or previous file (a comic's page)
  X or Esc                  back to the listing

SOUND (MP3, FLAC, WAV, Ogg Vorbis, AAC), where lyst runs on this computer
  Space                     play or pause
  Left / Right              back or on 5 seconds (Shift: 30), once playing
  Home                      back to the start, once playing
  Tab                       while playing: the waveform, a spectrogram, or an
                            octave-band analyzer. Ctrl-S saves the choice
  Click a button            the same: « 5s, Play or Pause, 5s »
  Leaving the file stops it.

MARKS AND FILES
  m <letter>                set a mark at the top line
  ' <letter>                jump to a mark
  [ / ]                     previous / next file (inside an archive,
                            the previous / next file in it)
  O                         open this file in its default application
  W                         open this file in the default web browser
  V                         edit this file in $VISUAL or $EDITOR, then reload
  B                         open the file browser at this file's directory
  y                         copy the current line (the one with the search
                            match, else the top line) to the clipboard
  Y                         copy this file's full path
  =                         file information: path, size, lines, type...

MOUSE
  Wheel                     scroll (sideways swipe, or Shift/Option/Ctrl+wheel:
                            horizontal, when wrap is off)
  F9                        turn mouse support off/on; off lets the
                            terminal select text for copying
  In the file browser: click selects, double-click opens, right-click
  goes up a directory, the wheel moves the selection.

OTHER
  h, F1 or ?                this help
  Ctrl-S or Alt-C           save the settings (wrap, line numbers, tabs,
                            encoding, regex, highlighting, mouse, browser
                            sort...) as the defaults for next time
  Ctrl-L                    redraw the screen
  X or Esc                  close (back to the file browser, if open)
  Q                         quit
";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub reverse: bool,
}

pub(crate) const fn st(fg: Color, bg: Color) -> Style {
    Style {
        fg,
        bg,
        bold: false,
        italic: false,
        underline: false,
        dim: false,
        reverse: false,
    }
}

pub(crate) struct Theme {
    pub text: Style,
    pub special: Style,
    pub gutter: Style,
    pub status: Style,
    pub hint: Style,
    pub error: Style,
    pub hit: Style,
    pub current: Style,
    pub select: Style,
    /// The browser's current folder, marked in its parent's column.
    pub trail: Style,
    pub dir: Style,
    /// Text colors cycled across table columns.
    pub columns: [Color; 6],
}

impl Theme {
    pub fn new(classic: bool) -> Self {
        if classic {
            Self::classic()
        } else {
            Self::modern()
        }
    }

    fn modern() -> Self {
        Theme {
            text: st(Color::Reset, Color::Reset),
            special: st(Color::DarkCyan, Color::Reset),
            gutter: st(Color::DarkGrey, Color::Reset),
            status: st(Color::Black, Color::Cyan),
            hint: st(Color::DarkGrey, Color::Reset),
            error: Style {
                bold: true,
                ..st(Color::Red, Color::Reset)
            },
            hit: st(Color::Black, Color::DarkYellow),
            current: st(Color::Black, Color::Yellow),
            select: st(Color::Black, Color::Grey),
            trail: st(Color::Reset, Color::DarkGrey),
            dir: Style {
                bold: true,
                ..st(Color::Cyan, Color::Reset)
            },
            columns: [
                Color::Reset,
                Color::DarkCyan,
                Color::DarkGreen,
                Color::DarkYellow,
                Color::DarkMagenta,
                Color::Blue,
            ],
        }
    }

    /// White on blue, like the DOS original.
    fn classic() -> Self {
        Theme {
            text: st(Color::Grey, Color::DarkBlue),
            special: st(Color::Yellow, Color::DarkBlue),
            gutter: st(Color::Cyan, Color::DarkBlue),
            status: st(Color::Black, Color::DarkCyan),
            hint: st(Color::Black, Color::DarkCyan),
            error: Style {
                bold: true,
                ..st(Color::White, Color::DarkRed)
            },
            hit: st(Color::Black, Color::Grey),
            current: st(Color::Black, Color::Yellow),
            select: st(Color::DarkBlue, Color::Grey),
            trail: st(Color::White, Color::Blue),
            dir: Style {
                bold: true,
                ..st(Color::White, Color::DarkBlue)
            },
            columns: [
                Color::Grey,
                Color::Yellow,
                Color::Cyan,
                Color::Green,
                Color::Magenta,
                Color::White,
            ],
        }
    }
}

#[derive(Clone)]
pub struct Options {
    pub wrap: bool,
    pub hex: bool,
    pub numbers: bool,
    pub tab: usize,
    pub encoding: Encoding,
    pub follow: bool,
    pub classic: bool,
    pub regex: bool,
    pub highlight: HlConfig,
    /// Interpret ANSI color escapes when a file contains them.
    pub ansi: bool,
    /// What's shown above a sound's details while it plays.
    pub sound_view: SoundView,
    /// Bands to an octave in the analyzer, if not as many as fit.
    pub octave_bands: Option<u8>,
}

/// Options as lyst starts with none given (highlighting off), for tests.
#[cfg(test)]
pub(crate) fn test_options() -> Options {
    Options {
        wrap: false,
        hex: false,
        numbers: false,
        tab: 8,
        encoding: Encoding::Utf8,
        follow: false,
        classic: false,
        regex: false,
        highlight: HlConfig::new(false, None, None).unwrap(),
        ansi: true,
        sound_view: SoundView::Waveform,
        octave_bands: None,
    }
}

/// What `out` shows on a `w` × `h` screen, for tests.
#[cfg(test)]
pub(crate) fn render(out: &[u8], w: u16, h: u16) -> vt100::Parser {
    use std::num::NonZeroU16;
    let mut p = vt100::Parser::new(NonZeroU16::new(h).unwrap(), NonZeroU16::new(w).unwrap(), 0);
    p.process(out);
    p
}

#[derive(Clone)]
pub enum Source {
    Stdin,
    Path(PathBuf),
}

impl Source {
    /// The document as the viewer shows it: `load`, then laid out if it's
    /// minified JSON or XML.
    pub fn open(&self) -> io::Result<Document> {
        self.load().map(auto_reformat)
    }

    /// The document as it is (for `cat`, and follow mode).
    pub fn load(&self) -> io::Result<Document> {
        match self {
            Source::Stdin => {
                let mut v = Vec::new();
                io::stdin().lock().read_to_end(&mut v)?;
                let (v, filter) = crate::preprocess::stdin(v)?;
                stream("<stdin>", v, filter)
            }
            // A named pipe or other stream (`lyst <(cmd)`) can be read only
            // once: read it as standard input is read.
            Source::Path(p) if std::fs::metadata(p).is_ok_and(|m| !m.is_file() && !m.is_dir()) => {
                let mut v = Vec::new();
                std::fs::File::open(p)?.read_to_end(&mut v)?;
                stream(&p.display().to_string(), v, None)
            }
            Source::Path(p) => {
                let mut note = None;
                if let Ok(origin) = crate::archive::Origin::file(p)
                    && let Some(d) = special(&p.display().to_string(), &origin, Some(p), &mut note)?
                {
                    return Ok(d);
                }
                let mut d = load_file(p)?;
                d.note = note;
                Ok(d)
            }
        }
    }
}

/// A document of bytes read from a stream, decompressed if they're
/// compressed and no preprocessor (`filter`) has been at them.
fn stream(name: &str, v: Vec<u8>, filter: Option<String>) -> io::Result<Document> {
    if filter.is_none() && crate::compress::detect(&v).is_some() {
        let shared: std::sync::Arc<[u8]> = v.into();
        let mut note = None;
        if let Some(d) = decompressed(
            name,
            &crate::archive::Origin::Bytes(shared.clone()),
            None,
            &mut note,
        )? {
            return Ok(d);
        }
        let mut d = Document::from_shared(name, shared);
        d.note = note;
        return Ok(d);
    }
    Ok(Document::from_bytes(name, v).filtered(filter))
}

/// What lyst shows in place of the bytes at `origin` itself, if anything:
/// a data file's table, a listing of its parts or of an archive, or a
/// compressed file's contents. `path` is the file's, if it's one, for the
/// input preprocessor. See `archive_listing` for `note`.
fn special(
    name: &str,
    origin: &crate::archive::Origin,
    path: Option<&Path>,
    note: &mut Option<String>,
) -> io::Result<Option<Document>> {
    if let Some(d) = archive_listing(name, origin, note)? {
        return Ok(Some(d));
    }
    if note.is_some() {
        return Ok(None);
    }
    if let Some(d) = rtf_document(name, origin)? {
        return Ok(Some(d));
    }
    decompressed(name, origin, path, note)
}

/// An RTF document's text, converted by lyst. None if it isn't RTF.
fn rtf_document(name: &str, origin: &crate::archive::Origin) -> io::Result<Option<Document>> {
    let head = origin
        .reader()
        .map(|mut r| crate::data::read_up_to(&mut r, 8))
        .unwrap_or_default();
    if !crate::rtf::is_rtf(&head) {
        return Ok(None);
    }
    let o = origin.clone();
    let converted = crate::preprocess::with_progress("Converting", name, move |cancel| {
        let max = crate::job::limits().text;
        let mut bytes = Vec::new();
        let mut r = crate::archive::Cancelable {
            inner: o.reader()?,
            cancel,
        };
        // RTF is seldom more text than markup; read enough for the most text shown.
        r.by_ref().take(max as u64 * 4).read_to_end(&mut bytes)?;
        let cut = (bytes.len() as u64) < o.len();
        io::Result::Ok((crate::rtf::convert(&bytes, max), cut))
    })?;
    let (rtf, cut) = match converted {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
        Err(_) => return Ok(None),
    };
    let full = rtf.text.len() >= crate::job::limits().text;
    let mut d = Document::from_bytes(name, rtf.text.into_bytes());
    d.converted = Some(crate::doc::Converted {
        from: "RTF",
        details: rtf.info,
    });
    if cut || full {
        d.note = Some(format!(
            "Showing the first {} of the document's text",
            crate::compress::size(d.len() as u64)
        ));
    }
    Ok(Some(d))
}

/// `doc`, laid out if it's minified JSON or XML; else as it is. Only text
/// lyst reads itself: not a preprocessor's output, a table or listing, or
/// text lyst converted.
pub fn auto_reformat(doc: Document) -> Document {
    if doc.filter.is_some()
        || doc.archive.is_some()
        || doc.table.is_some()
        || doc.converted.is_some()
        || doc.reformatted.is_some()
        || doc.bgzf().is_some()
    {
        return doc;
    }
    let head = doc.head(64 << 10);
    let Some(kind) = crate::reformat::kind(&doc.name, &head) else {
        return doc;
    };
    if !crate::reformat::minified(&head) || doc.looks_binary() {
        return doc;
    }
    drop(head);
    reformat_doc(doc, kind)
}

/// `doc` reformatted as `kind`, or `doc` itself back if that was canceled.
fn reformat_doc(doc: Document, kind: crate::reformat::Kind) -> Document {
    let max = crate::job::limits().text;
    // Laying out adds bytes; more source than this can't fit in `max`,
    // unless it's mostly spaces.
    let take = doc.len().min(max.saturating_mul(2));
    let bytes: std::sync::Arc<[u8]> = doc.read(0..take).into_owned().into();
    let shared = bytes.clone();
    let done = crate::preprocess::with_progress("Reformatting", &doc.name, move |cancel| {
        crate::reformat::run(kind, &shared, max, cancel)
    });
    let Ok(Some(out)) = done else { return doc };
    drop(bytes);
    let mut d = Document::from_bytes(doc.name.clone(), out.text);
    d.compressed = doc.compressed;
    d.note = if out.cut || take < doc.len() {
        Some(format!(
            "Showing the first {} reformatted (P shows the file as it is)",
            crate::compress::size(d.len() as u64)
        ))
    } else {
        doc.note.clone()
    };
    d.reformatted = Some(crate::doc::Reformatted {
        kind,
        original: Box::new(doc),
        src: out.src,
    });
    d
}

/// A compressed file's contents: a table or listing if it holds a data
/// file or an archive, else the decompressed bytes. None if it isn't
/// compressed or can't be decompressed (with `note` saying why). If it
/// holds something binary, a preprocessor gets the file instead, if it
/// takes it: lesspipe can show a `.pdf.gz` as text, say.
fn decompressed(
    name: &str,
    origin: &crate::archive::Origin,
    path: Option<&Path>,
    note: &mut Option<String>,
) -> io::Result<Option<Document>> {
    use crate::compress;
    let head = origin
        .reader()
        .map(|mut r| crate::data::read_up_to(&mut r, 64))
        .unwrap_or_default();
    let Some(codec) = compress::detect(&head) else {
        return Ok(None);
    };
    if codec == compress::Codec::Bgzf
        && let Some(d) = bgzf_document(name, origin)?
    {
        return Ok(Some(d));
    }
    let o = origin.clone();
    let limit = crate::job::limits().decompress;
    let unpacked = crate::preprocess::with_progress("Decompressing", name, move |cancel| {
        compress::unpack(&o, codec, limit, cancel)
    })?;
    let u = match unpacked {
        Ok(u) => u,
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
        Err(e) => {
            *note = Some(format!("Showing the file as it is: {e}"));
            return Ok(None);
        }
    };
    let mark = |mut d: Document, inner_note: Option<String>| {
        d.compressed = Some((codec, origin.len()));
        d.note = inner_note.or_else(|| u.note.clone()).or(d.note.take());
        Some(d)
    };
    let mut doc = if might_contain(&u.bytes) {
        let shared: std::sync::Arc<[u8]> = u.bytes.into();
        let mut inner_note = None;
        if let Some(d) = archive_listing(
            name,
            &crate::archive::Origin::Bytes(shared.clone()),
            &mut inner_note,
        )? {
            return Ok(mark(d, inner_note));
        }
        Document::from_shared(name, shared)
    } else {
        Document::from_bytes(name, u.bytes)
    };
    if doc.looks_binary()
        && let Some(p) = path
        && let Some((bytes, filter)) = crate::preprocess::file(p)?
    {
        return Ok(Some(
            Document::from_bytes(name, bytes).filtered(Some(filter)),
        ));
    }
    doc.compressed = Some((codec, origin.len()));
    doc.note = u.note;
    Ok(Some(doc))
}

/// A bgzip file on disk, read a block at a time rather than decompressed
/// whole, so any size opens at once. None if it's in memory, turns out not
/// to be bgzip after all, or holds something other than text (an archive,
/// a data file, something binary): that's decompressed whole, as any other
/// compressed file is.
fn bgzf_document(name: &str, origin: &crate::archive::Origin) -> io::Result<Option<Document>> {
    use crate::bgzf::{Bgzf, Packed};
    let crate::archive::Origin::File { path, start, len } = origin else {
        return Ok(None);
    };
    // SAFETY: as in `doc::load`: read-only, and a file cut short under it
    // is the same risk every mmap-based pager takes.
    let map = unsafe { memmap2::Mmap::map(&std::fs::File::open(path)?)? };
    let Some(range) = usize::try_from(*start)
        .ok()
        .and_then(|s| Some(s..s.checked_add(usize::try_from(*len).ok()?)?))
    else {
        return Ok(None);
    };
    if range.end > map.len() {
        return Ok(None);
    }
    let packed = Packed::Mapped(map, range);
    let mapped = crate::preprocess::with_progress("Reading", name, move |cancel| {
        Bgzf::new(packed, &mut |_| {
            cancel.load(std::sync::atomic::Ordering::Relaxed)
        })
    })?;
    let g = match mapped {
        Ok(g) => g,
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
        Err(_) => return Ok(None),
    };
    let mut d = Document::from_bgzf(name, g);
    if might_contain(&d.head(1024)) || d.looks_binary() {
        return Ok(None);
    }
    d.compressed = Some((crate::compress::Codec::Bgzf, origin.len()));
    Ok(Some(d))
}

/// A data file's table, or the listing of its parts or of an archive's
/// contents, for the file at `origin`. None if it's none of these (or
/// turns out not to be readable as one), with `note` saying why when it
/// looked like a data file. Fails only if canceled.
fn archive_listing(
    name: &str,
    origin: &crate::archive::Origin,
    note: &mut Option<String>,
) -> io::Result<Option<Document>> {
    use crate::data::{Book, Kind};
    if let Some(kind) = crate::data::detect(origin) {
        let (o, n) = (origin.clone(), name.to_string());
        let loaded = crate::preprocess::with_progress("Reading", name, move |cancel| {
            crate::data::load(&o, kind, &n, cancel)
        })?;
        match loaded {
            Ok(c) => {
                if let Some(d) = data_document(name, c) {
                    return Ok(Some(d));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
            // Other OLE files (Word, Outlook) look like .xls at first.
            Err(_) if kind == Kind::Book(Book::Xls) => {}
            Err(e) => *note = Some(format!("Showing the file as it is: {e}")),
        }
    }
    let Some(kind) = crate::archive::detect(origin) else {
        return Ok(None);
    };
    let (o, n) = (origin.clone(), name.to_string());
    let listed = crate::preprocess::with_progress("Listing", name, move |cancel| {
        let (mut text, mut index) = crate::archive::listing(&o, kind, cancel)?;
        if crate::comic::is_comic(&n, &index) {
            crate::comic::annotate(&mut text, &mut index, cancel);
        }
        io::Result::Ok((text, index))
    })?;
    match listed {
        Ok((bytes, index)) => {
            let mut d = Document::from_bytes(name, bytes);
            d.archive = Some(std::sync::Arc::new(index));
            Ok(Some(d))
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
        Err(_) => Ok(None),
    }
}

/// Whether the bytes at `origin` are an image lyst shows as a picture.
fn is_image(origin: &crate::archive::Origin) -> bool {
    use crate::data::{Kind, media::What};
    matches!(crate::data::detect(origin), Some(Kind::Media(m)) if m.what == What::Image)
}

/// Whether a file taken out of an archive might be an archive or data file
/// itself, judged by its first bytes, before copying it to check properly.
fn might_contain(b: &[u8]) -> bool {
    let head = &b[..b.len().min(1024)];
    crate::archive::detect(&crate::archive::Origin::Bytes(head.into())).is_some()
        || crate::data::might_be(head)
        || crate::compress::detect(head).is_some()
}

/// The document for a table or listing read from a data file.
fn data_document(name: &str, c: crate::archive::Contents) -> Option<Document> {
    use crate::archive::Contents;
    match c {
        Contents::Table(t) => Some(Document::from_table(name, &t)),
        Contents::Listing(text, index) => {
            let mut d = Document::from_bytes(name, text);
            d.archive = Some(std::sync::Arc::new(index));
            Some(d)
        }
        Contents::Bytes(b) => Some(Document::from_bytes(name, b)),
        Contents::Range { .. } => None,
    }
}

/// Loads a file as it is, or as its input preprocessor presents it.
/// Whether `p` is JSON or XML, which lyst lays out itself (`P`), so a
/// preprocessor doesn't get it (lesspipe may run jq on JSON).
fn json_or_xml(p: &Path) -> bool {
    let head = std::fs::File::open(p)
        .map(|mut f| crate::data::read_up_to(&mut f, 64))
        .unwrap_or_default();
    crate::reformat::kind(&p.to_string_lossy(), &head).is_some()
}

fn load_file(p: &Path) -> io::Result<Document> {
    if crate::table::reads_directly(&p.to_string_lossy()) || large_text(p) || json_or_xml(p) {
        return Document::open(p);
    }
    match crate::preprocess::file(p)? {
        Some((bytes, filter)) => {
            // Preprocessors such as lesspipe pass plain text through
            // unchanged, or only add colors (lesspipe runs bat when
            // LESS has -R). Use the original file then, so it stays
            // memory-mapped and keeps follow mode and our own syntax
            // highlighting, which S can toggle.
            let same = |orig: &Document| {
                let all = orig.read(0..orig.len());
                *all == *bytes
                    || (memchr::memchr(0x1b, &bytes).is_some()
                        && encoding::strip_ansi(&bytes) == *all)
            };
            if let Ok(orig) = Document::open(p)
                && same(&orig)
            {
                return Ok(orig);
            }
            Ok(Document::from_bytes(p.display().to_string(), bytes).filtered(Some(filter)))
        }
        None => Document::open(p),
    }
}

/// Files at least this big that look like text skip the input
/// preprocessor.
const LARGE_TEXT: u64 = 64 << 20;

/// Whether `p` is a large text file, shown as it is rather than through
/// the input preprocessor. A preprocessor such as lesspipe passes text
/// through unchanged, but its output has to be read whole and compared with
/// the file to know that: as much memory as the file, and as long as it
/// takes to read. Binary files (PDFs, Word documents) still go through it,
/// however big, since it's what turns them into text.
fn large_text(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() >= LARGE_TEXT)
        && crate::external::looks_binary(p).is_ok_and(|b| !b)
}

/// The regular file at `p` for a preview: as `Source::load` shows it, within
/// the limits of the background job it's loaded in, but only the first
/// `max` bytes of a file shown as it is (memory-mapped, so a huge file isn't
/// read or indexed). A note says when it's cut short.
pub fn load_head(p: &Path, max: u64) -> io::Result<Document> {
    let name = p.display().to_string();
    let mut note = None;
    if let Ok(origin) = crate::archive::Origin::file(p)
        && let Some(d) = special(&name, &origin, Some(p), &mut note)?
    {
        return Ok(d);
    }
    let len = std::fs::metadata(p)?.len();
    let mut head = Document::open_range(name.clone(), p, 0, len.min(max))?;
    let cut = |n: u64| {
        format!(
            "Showing the first {} of {}",
            crate::compress::size(n),
            crate::compress::size(len)
        )
    };
    head.note = note.or_else(|| (len > max).then(|| cut(max)));
    if crate::table::reads_directly(&name) || large_text(p) || json_or_xml(p) {
        return Ok(head);
    }
    if let Some((bytes, filter)) = crate::preprocess::file(p)? {
        // Passed through unchanged, or only colored: the file itself, as in
        // `load_file`.
        let plain = if memchr::memchr(0x1b, &bytes).is_some() {
            encoding::strip_ansi(&bytes)
        } else {
            bytes.clone()
        };
        if plain.len() as u64 >= len.min(max) && plain.starts_with(&head.read(0..head.len())) {
            return Ok(head);
        }
        let full = bytes.len() >= crate::job::limits().preprocessed;
        let mut d = Document::from_bytes(name, bytes).filtered(Some(filter));
        if full {
            d.note = Some(format!(
                "Showing the first {} of the preprocessor's output",
                crate::compress::size(d.len() as u64)
            ));
        }
        return Ok(d);
    }
    Ok(head)
}

/// The progress shown while lines are counted.
fn counting(doc: &Document) -> String {
    format!(
        "Counting lines, {}%",
        doc.indexed_bytes() * 100 / doc.len().max(1)
    )
}

/// Per-file scroll position.
#[derive(Default)]
struct View {
    top_line: usize,
    /// Wrapped row within `top_line` that is at the top of the screen.
    top_sub: usize,
    hscroll: usize,
    hex: bool,
    hex_top: usize,
    cur_match: Option<Match>,
    marks: HashMap<char, usize>,
    /// Last line drawn on the previous frame.
    bottom_line: usize,
    /// Syntax highlighter, if a syntax was recognized for this file.
    hl: Option<DocHighlighter>,
    /// Interpret ANSI escape sequences as colors.
    ansi: bool,
    /// Show delimited text as aligned columns.
    table: Option<Table>,
    /// Set while lines are filtered or sorted: the document shown is built
    /// from this original.
    derived: Option<Box<Derived>>,
    /// The selected line of an archive listing, which Enter opens.
    row: Option<usize>,
    /// For a file opened from an archive: its place among the archive's
    /// entries, for turning to the next page.
    entry: Option<usize>,
    /// An image file's picture, shown in place of its metadata table.
    image: Option<Box<Image>>,
    /// Whether this file was checked for a picture.
    image_tried: bool,
    /// A sound file's waveform, shown above its metadata table.
    wave: Option<crate::waveform::Waveform>,
    /// Whether this file was checked for a waveform.
    wave_tried: bool,
}

/// An image file's decoded picture, and how it's shown.
struct Image {
    decoded: crate::picture::Decoded,
    /// Scaled to the text area last drawn: its columns and rows.
    fitted: Option<((usize, usize), crate::picture::Picture)>,
    /// Shown rather than the metadata table (I switches).
    on: bool,
    /// At full resolution, for a terminal with an image protocol: where it
    /// was made for (the text area and cell size) and the picture.
    graphic: Option<(GraphicKey, crate::picture::Graphic)>,
    /// Where it was last sent, and the screen's epoch then: not sent again
    /// while both are the same.
    sent: Option<(GraphicKey, u64)>,
}

/// The text area a full-resolution picture was made for: its left column,
/// top row, columns and rows, and the cell size in pixels.
type GraphicKey = (usize, usize, usize, usize, Option<(u32, u32)>);

/// The original document behind a filtered or sorted one.
struct Derived {
    base: Document,
    base_view: View,
    ops: Vec<Op>,
    /// Shown line -> original line.
    map: Vec<usize>,
}

impl View {
    fn new(doc: &Document, opts: &Options) -> Self {
        let hex = opts.hex || doc.looks_binary();
        let ansi = opts.ansi && doc.has_ansi();
        // A preprocessor may have laid the table out already (lesspipe runs
        // csvlook on .csv.gz); only add our own if the separator survived.
        let named = match (&doc.archive, &doc.table) {
            (Some(a), _) => Some(Format::listing(a.kind.label())),
            (None, Some((f, _))) => Some(*f),
            (None, None) => Format::for_doc(doc).filter(|f| {
                doc.filter.is_none() || Format::sniff(doc).is_some_and(|s| s.same_separator(f))
            }),
        };
        let table = match named {
            Some(f) if !hex => Some(Table::new(doc, f, &|b: &[u8], max| {
                encoding::layout(b, opts.encoding, opts.tab, max, ansi)
            })),
            _ => None,
        };
        let row = if doc.archive.is_some() {
            first_row(doc, table.as_ref())
        } else {
            None
        };
        View {
            hex,
            hl: DocHighlighter::detect(doc, &opts.highlight),
            ansi,
            table,
            row,
            ..View::default()
        }
    }
}

/// The first entry line of an archive listing shown as `table`, if any.
fn first_row(doc: &Document, table: Option<&Table>) -> Option<usize> {
    let first = table?.header.map_or(0, |h| h + 1);
    (first < doc.line_count()).then_some(first)
}

struct Slot {
    source: Source,
    parked: Option<(Document, View)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dir {
    Forward,
    Backward,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PromptKind {
    Find(Dir),
    Goto,
    Filter,
}

enum Mode {
    Normal,
    Prompt {
        kind: PromptKind,
        input: String,
        hist: Option<usize>,
    },
    Help {
        scroll: usize,
    },
    /// File information (`=`), shown like the help page.
    Info {
        scroll: usize,
    },
    Mark {
        set: bool,
    },
    /// The theme picker (`K`).
    Themes(Box<ThemePicker>),
}

pub struct App {
    slots: Vec<Slot>,
    cur: usize,
    doc: Document,
    view: View,
    opts: Options,
    theme: Theme,
    search: Option<Search>,
    last_dir: Dir,
    /// In follow mode, the file has gone (rotated away, not yet replaced).
    follow_missing: bool,
    /// How much filtering and sorting take on (smaller in tests).
    row_limits: rows::Limits,
    history: Vec<String>,
    mode: Mode,
    message: Option<(String, bool)>,
    /// The screen area drawn in: `width` × `height` from column `left`,
    /// row `top`. The whole terminal, except for a preview.
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    /// Whether the status and bottom bars are drawn (not in a preview).
    chrome: bool,
    /// Whether pictures are drawn in 24-bit color.
    truecolor: bool,
    /// line index -> wrapped row count, for the current width/encoding.
    wrap_cache: HashMap<usize, usize>,
    pub quit: bool,
    /// Quit the whole program, not just return to the file browser.
    pub quit_all: bool,
    /// Set when the user asks for the file browser: (directory, file to select).
    pub want_browser: Option<(PathBuf, Option<String>)>,
    /// Set when the user asks to edit this file; the caller runs the editor.
    pub want_edit: Option<PathBuf>,
    /// A binary file the user was warned about; editing it again goes ahead.
    edit_warned: Option<PathBuf>,
    /// Launched from the file browser, so exiting returns there.
    pub from_browser: bool,
    pub full_redraw: bool,
    /// Text to put on the clipboard with the next frame (OSC 52).
    clipboard: Option<String>,
    /// While viewing a file inside an archive: the listings it was opened
    /// from, innermost last. X goes back to them.
    stack: Vec<(Document, View)>,
    /// When and where the left button last went down, for double-clicks.
    last_click: Option<(std::time::Instant, usize)>,
    speaker: crate::sound::Speaker,
    /// Whether the sound file shown can be played, or why not, as of the
    /// last time that was checked.
    playable: crate::sound::Check,
    /// The sound file shown, while it's playing or paused.
    playing: Option<Playing>,
    /// Whether the terminal reports clicks, so there's a use for buttons.
    pub mouse: bool,
}

/// A sound being played.
struct Playing {
    player: Box<dyn crate::sound::Player>,
    paused: bool,
    /// Where it was when last drawn: the second and the playhead's column.
    shown: (u64, usize),
    /// What the spectrogram and the analyzer are drawn from, once either
    /// is shown.
    scope: Option<Box<Scope>>,
}

/// A button under a sound's waveform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Rewind,
    Play,
    Forward,
}

/// How far Left and Right and the buttons move in a sound, in seconds, and
/// with Shift.
const SEEK: i64 = 5;
const SEEK_FAR: i64 = 30;

impl App {
    pub fn new(sources: Vec<Source>, first: usize, doc: Document, opts: Options) -> Self {
        Self::build(sources, first, doc, opts, true)
    }

    /// A viewer, drawn with its status and bottom bars (`chrome`) or as a
    /// preview without them.
    fn build(
        sources: Vec<Source>,
        first: usize,
        doc: Document,
        opts: Options,
        chrome: bool,
    ) -> Self {
        let (w, h) = terminal::size().unwrap_or((80, 25));
        let theme = Theme::new(opts.classic);
        let slots: Vec<Slot> = sources
            .into_iter()
            .map(|source| Slot {
                source,
                parked: None,
            })
            .collect();
        let mut app = App {
            view: View::default(),
            slots,
            cur: first,
            doc,
            opts,
            theme,
            search: None,
            last_dir: Dir::Forward,
            follow_missing: false,
            row_limits: rows::LIMITS,
            history: Vec::new(),
            mode: Mode::Normal,
            message: None,
            left: 0,
            top: 0,
            width: w as usize,
            height: h as usize,
            chrome,
            truecolor: crate::picture::truecolor(),
            wrap_cache: HashMap::new(),
            quit: false,
            quit_all: false,
            want_browser: None,
            want_edit: None,
            edit_warned: None,
            from_browser: false,
            full_redraw: false,
            clipboard: None,
            stack: Vec::new(),
            last_click: None,
            speaker: crate::sound::Speaker::system(),
            playable: Err(""),
            playing: None,
            mouse: false,
        };
        app.view = app.fresh_view();
        app.attach_image();
        app.attach_wave();
        if app.view.hex && !app.opts.hex {
            app.flash("Binary file: showing hex (H to toggle)");
        }
        app.show_note();
        if app.opts.follow {
            app.go_end();
        }
        app
    }

    /// A preview of `doc` for the file browser: the text area alone, with
    /// no bars, in the `w` × `h` area at column `x`, row `y`.
    pub fn preview(
        doc: Document,
        mut opts: Options,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
    ) -> Self {
        opts.follow = false;
        let path = PathBuf::from(&doc.name);
        let mut app = App::build(vec![Source::Path(path)], 0, doc, opts, false);
        app.message = None;
        app.place(x, y, w, h);
        app
    }

    /// Moves a preview to the `w` × `h` area at column `x`, row `y`.
    pub fn place(&mut self, x: usize, y: usize, w: usize, h: usize) {
        if (w, h) != (self.width, self.height) {
            self.invalidate_layout();
        }
        (self.left, self.top, self.width, self.height) = (x, y, w, h);
    }

    /// Draws a preview's text area (the caller begins and ends the frame).
    pub fn draw_preview(&mut self, out: &mut impl Write) -> io::Result<()> {
        self.draw_body(out)
    }

    /// Scrolls a preview for a key (Up, Down, PgUp, PgDn, Home, End, Left,
    /// Right). False for other keys.
    pub fn scroll_preview(&mut self, code: KeyCode) -> bool {
        let page = self.text_rows().saturating_sub(1).max(1);
        match code {
            KeyCode::Down => self.scroll_down(1),
            KeyCode::Up => self.scroll_up(1),
            KeyCode::PageDown => self.scroll_down(page),
            KeyCode::PageUp => self.scroll_up(page),
            KeyCode::Home => self.go_top(),
            KeyCode::End => self.go_end(),
            KeyCode::Right => self.hscroll_by(8),
            KeyCode::Left => self.hscroll_by(-8),
            _ => return false,
        }
        true
    }

    /// Scrolls a preview for the mouse wheel. False for other events.
    pub fn wheel_preview(&mut self, kind: MouseEventKind) -> bool {
        match kind {
            MouseEventKind::ScrollDown => self.scroll_down(3),
            MouseEventKind::ScrollUp => self.scroll_up(3),
            MouseEventKind::ScrollRight => self.hscroll_by(8),
            MouseEventKind::ScrollLeft => self.hscroll_by(-8),
            _ => return false,
        }
        true
    }

    /// The line of the file at the top, counted from 1.
    pub fn top_line(&self) -> usize {
        self.orig_line(self.view.top_line) + 1
    }

    /// The document shown.
    pub fn into_document(self) -> Document {
        self.doc
    }

    /// How the file is shown, for a preview's title: codec, preprocessor,
    /// table format or syntax, and hex.
    pub fn view_labels(&self) -> Vec<&str> {
        let mut labels = Vec::new();
        if let Some((codec, _)) = self.doc.compressed {
            labels.push(codec.label());
        }
        if let Some(f) = &self.doc.filter {
            labels.push(f.as_str());
        }
        if let Some(c) = &self.doc.converted {
            labels.push(c.from);
        }
        if self.doc.reformatted.is_some() {
            labels.push("reformatted");
        }
        if self.view.hex {
            labels.push("HEX");
        } else if let Some(t) = &self.view.table {
            labels.push(t.format.label);
        } else if let Some(h) = &self.view.hl
            && self.opts.highlight.enabled
            && !self.view.ansi
        {
            labels.push(h.name());
        }
        labels
    }

    /// Decodes the picture of an image file being viewed, the first time
    /// it's shown. Not in a preview, which has its own, nor for a file
    /// taken from an archive.
    fn attach_image(&mut self) {
        if !self.chrome || self.view.image_tried || !self.stack.is_empty() {
            return;
        }
        self.view.image_tried = true;
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        if self.view.hex || !crate::picture::is_image(&path) {
            return;
        }
        let name = path.display().to_string();
        match crate::preprocess::with_progress("Decoding", &name, move |_| {
            crate::picture::decode(&path)
        }) {
            Ok(Ok(decoded)) => {
                // Asks the terminal about image protocols now, the first
                // time, rather than in the middle of drawing.
                crate::picture::graphics();
                self.view.image = Some(Box::new(Image {
                    decoded,
                    fitted: None,
                    on: true,
                    graphic: None,
                    sent: None,
                }));
            }
            Ok(Err(e)) => self.flash(format!("Can't show the picture: {e}")),
            Err(e) => self.flash(format!("Not showing the picture: {e}")),
        }
    }

    /// Starts decoding the waveform of a sound file, the first time it's
    /// shown: in a preview too, unless the file is very big. Not for a file
    /// taken from an archive, whose bytes `open_entry` has.
    fn attach_wave(&mut self) {
        if self.view.wave_tried || !self.stack.is_empty() {
            return;
        }
        self.view.wave_tried = true;
        // Only over a metadata table, and never opening a pipe again.
        if self.doc.table.is_none() || self.view.table.is_none() {
            return;
        }
        let Some(path) = self.current_path().filter(|p| p.is_file()) else {
            return;
        };
        let max = if self.chrome {
            u64::MAX
        } else {
            crate::waveform::PREVIEW_MAX
        };
        self.view.wave = crate::archive::Origin::file(path)
            .ok()
            .and_then(|o| crate::waveform::Waveform::start(o, max));
        self.check_sound();
    }

    /// Finds out whether a sound file being viewed can be played.
    fn check_sound(&mut self) {
        if self.chrome && self.view.wave.is_some() {
            self.playable = self.speaker.check();
        }
    }

    /// Whether this is a sound file that decodes, not shown as a hex dump.
    fn sound_on(&self) -> bool {
        !self.view.hex && self.view.wave.as_ref().is_some_and(|w| !w.failed())
    }

    /// The rows the waveform, or the view in its place, takes at the top of
    /// the text area, with the one under it, which has the buttons or is
    /// blank. A window too short for the waveform still gets the buttons.
    /// None over a page of help.
    fn wave_rows(&self) -> usize {
        if !self.sound_on() || matches!(self.mode, Mode::Help { .. } | Mode::Info { .. }) {
            return 0;
        }
        match crate::waveform::rows_for(self.width, self.area_rows(), !self.chrome) {
            0 => usize::from(!self.buttons().is_empty()),
            n => n + 1,
        }
    }

    /// Whether the spectrogram or the analyzer is shown, not the waveform.
    fn scope_on(&self) -> bool {
        self.playing.is_some() && self.opts.sound_view != SoundView::Waveform
    }

    /// Tab: what's shown above a sound's details while it plays.
    fn next_sound_view(&mut self) {
        if self.playing.is_none() {
            return self.flash("Tab changes the view while the sound plays (Space plays it)");
        }
        self.opts.sound_view = self.opts.sound_view.next();
        self.flash(self.opts.sound_view.label());
        self.normalize();
    }

    /// The spectrogram or the analyzer, in `rows` rows from screen row `y`.
    fn draw_scope(&self, out: &mut impl Write, y: usize, rows: usize) -> io::Result<()> {
        let Some(scope) = self.playing.as_ref().and_then(|p| p.scope.as_ref()) else {
            return (0..rows).try_for_each(|i| self.painter().finish(out, y + i, self.theme.text));
        };
        let text = self.theme.gutter;
        if self.opts.sound_view == SoundView::Spectrogram {
            for (i, (label, row)) in scope.spectrogram(self.width, rows).iter().enumerate() {
                let mut p = self.painter();
                p.text(text, label);
                crate::picture::paint(&mut p, row, self.truecolor, self.theme.text.bg);
                p.finish(out, y + i, self.theme.text)?;
            }
        } else {
            for (i, row) in scope
                .analyzer(self.width, rows, self.opts.octave_bands)
                .iter()
                .enumerate()
            {
                let mut p = self.painter();
                for &(c, ink) in row {
                    let style = ink.map_or(text, |c| {
                        st(crate::picture::color(c, self.truecolor), self.theme.text.bg)
                    });
                    p.put(style, c, 1);
                }
                p.finish(out, y + i, self.theme.text)?;
            }
        }
        Ok(())
    }

    /// The buttons under the waveform: each one's first column and label.
    /// None where lyst can't play or be clicked.
    fn buttons(&self) -> Vec<(usize, Button, &'static str)> {
        const GAP: usize = 2;
        // Both labels are as wide, so nothing moves.
        let play = if self.playing.as_ref().is_some_and(|p| !p.paused) {
            "[ || Pause ]"
        } else {
            "[  ▶ Play  ]"
        };
        let all = [
            (Button::Rewind, "[ « 5s ]"),
            (Button::Play, play),
            (Button::Forward, "[ 5s » ]"),
        ];
        let width = all.iter().map(|(_, l)| l.width() + GAP).sum::<usize>() - GAP;
        if !self.chrome
            || !self.mouse
            || self.playable.is_err()
            || self.width < width
            || self.area_rows() < 3
        {
            return Vec::new();
        }
        let mut x = (self.width - width) / 2;
        all.into_iter()
            .map(|(b, label)| {
                let at = x;
                x += label.width() + GAP;
                (at, b, label)
            })
            .collect()
    }

    /// The waveform and the buttons, above the table.
    fn draw_wave(&mut self, out: &mut impl Write) -> io::Result<()> {
        let rows = self.wave_rows();
        if rows == 0 {
            return Ok(());
        }
        let at = self.play_place();
        if let (Some(p), Some(at)) = (&mut self.playing, at) {
            p.shown = at;
        }
        let Some(w) = &self.view.wave else {
            return Ok(());
        };
        let scope = self.scope_on() && rows > 1;
        let picture = if scope {
            Vec::new()
        } else {
            w.picture(self.width, rows - 1, at.map(|(_, x)| x))
        };
        if scope {
            self.draw_scope(out, self.area_top(), rows - 1)?;
        }
        for y in if scope { rows - 1 } else { 0 }..rows {
            let mut p = self.painter();
            if let Some(row) = picture.get(y) {
                crate::picture::paint(&mut p, row, self.truecolor, self.theme.text.bg);
            } else {
                for (x, _, label) in self.buttons() {
                    p.text(self.theme.text, &" ".repeat(x - p.col));
                    p.text(self.theme.status, label);
                }
            }
            p.finish(out, self.area_top() + y, self.theme.text)?;
        }
        Ok(())
    }

    /// Where the sound being played is: the second, and the waveform's
    /// column.
    fn play_place(&self) -> Option<(u64, usize)> {
        let (p, w) = (self.playing.as_ref()?, self.view.wave.as_ref()?);
        let (pos, total) = (p.player.status().pos, w.duration());
        let part = pos.as_secs_f64() / total.as_secs_f64().max(0.001);
        Some((
            pos.as_secs(),
            ((part * self.width as f64) as usize).min(self.width.saturating_sub(1)),
        ))
    }

    /// The sound shown, ready to play or playing; opens it, paused at its
    /// start, if it isn't yet. Says why if it can't be played.
    fn player(&mut self) -> Option<&mut Playing> {
        if self.playing.is_none() {
            let origin = self.view.wave.as_ref()?.origin().clone();
            // A device may have been plugged in, or out, since.
            self.playable = self.speaker.check();
            match self.playable.and_then(|()| self.speaker.open(origin)) {
                Ok(player) => {
                    self.playing = Some(Playing {
                        player,
                        paused: true,
                        shown: (0, 0),
                        scope: None,
                    })
                }
                Err(e) => self.error(e),
            }
        }
        self.playing.as_mut()
    }

    /// Space, or the middle button: plays the sound, or pauses it.
    fn play_or_pause(&mut self) {
        let Some(p) = self.player() else { return };
        p.paused = !p.paused;
        if p.paused {
            p.player.pause()
        } else {
            p.player.play()
        }
    }

    /// Moves `by` seconds in the sound. Past its end, it's over (decoders
    /// differ in what they make of that, so they aren't asked).
    fn seek_by(&mut self, by: i64) {
        let end = self
            .view
            .wave
            .as_ref()
            .map(crate::waveform::Waveform::duration)
            .unwrap_or_default();
        let Some(p) = self.player() else { return };
        let (pos, step) = (
            p.player.status().pos,
            std::time::Duration::from_secs(by.unsigned_abs()),
        );
        match pos + step {
            _ if by < 0 => p.player.seek(pos.saturating_sub(step)),
            to if to < end => p.player.seek(to),
            _ => self.playing = None,
        }
    }

    fn press(&mut self, b: Button, far: bool) {
        let step = if far { SEEK_FAR } else { SEEK };
        match b {
            Button::Rewind => self.seek_by(-step),
            Button::Play => self.play_or_pause(),
            Button::Forward => self.seek_by(step),
        }
    }

    /// The button at a place on the screen.
    fn button_at(&self, col: usize, row: usize) -> Option<Button> {
        let rows = self.wave_rows();
        if rows == 0 || row + 1 != self.area_top() + rows {
            return None;
        }
        self.buttons()
            .into_iter()
            .find(|(x, _, label)| (*x..x + label.width()).contains(&col))
            .map(|(_, b, _)| b)
    }

    /// The keys that play a sound file. Returns false for keys it leaves to
    /// the usual handling: Left, Right and Home are its own only while it's
    /// playing or paused.
    fn sound_key(&mut self, k: &KeyEvent) -> bool {
        if !self.sound_on() {
            return false;
        }
        let far = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Char(' ') => self.press(Button::Play, false),
            KeyCode::Tab => self.next_sound_view(),
            KeyCode::Left if self.playing.is_some() => self.press(Button::Rewind, far),
            KeyCode::Right if self.playing.is_some() => self.press(Button::Forward, far),
            KeyCode::Home if self.playing.is_some() => {
                if let Some(p) = &mut self.playing {
                    p.player.seek(std::time::Duration::ZERO);
                }
            }
            _ => return false,
        }
        true
    }

    /// Follows the sound being played. True if the screen should change.
    fn tick_sound(&mut self) -> bool {
        let Some(p) = &self.playing else { return false };
        let status = p.player.status();
        if status.error.is_some() || status.ended {
            self.playing = None;
            if let Some(e) = status.error {
                self.error(format!("Can't play it: {e}"));
            }
            return true;
        }
        let moved = self.play_place().is_some_and(|at| at != p.shown);
        let wanted = self.scope_on();
        let Some(p) = &mut self.playing else {
            return moved;
        };
        if !wanted {
            p.scope = None;
            return moved;
        }
        if p.scope.is_none() {
            p.scope = p.player.tap().map(|t| Box::new(Scope::new(t)));
        }
        p.scope
            .as_mut()
            .is_some_and(|s| s.advance(std::time::Instant::now()))
            || moved
    }

    /// Whether the waveform is still filling in.
    pub fn wave_filling(&self) -> bool {
        self.view.wave.as_ref().is_some_and(|w| !w.settled())
    }

    /// Whether there's more of the waveform to draw.
    pub fn tick_wave(&mut self) -> bool {
        self.view
            .wave
            .as_mut()
            .is_some_and(crate::waveform::Waveform::tick)
    }

    /// The picture of an image taken from an archive, decoded.
    fn picture_from(&mut self, name: &str, origin: crate::archive::Origin) -> Option<Box<Image>> {
        let decoded = crate::preprocess::with_progress("Decoding", name, move |_| {
            let mut bytes = Vec::new();
            origin
                .reader()
                .and_then(|mut r| r.read_to_end(&mut bytes))
                .map_err(|e| e.to_string())?;
            crate::picture::decode_bytes(&bytes)
        });
        match decoded {
            Ok(Ok(decoded)) => {
                crate::picture::graphics();
                Some(Box::new(Image {
                    decoded,
                    fitted: None,
                    on: true,
                    graphic: None,
                    sent: None,
                }))
            }
            Ok(Err(e)) => {
                self.flash(format!("Can't show the picture: {e}"));
                None
            }
            Err(_) => None,
        }
    }

    /// Whether the picture of an image file is shown.
    fn picture_on(&self) -> bool {
        self.view.image.as_ref().is_some_and(|i| i.on) && !self.view.hex
    }

    /// I: switches an image file between its picture and its metadata.
    fn toggle_picture(&mut self) {
        match &mut self.view.image {
            Some(i) => {
                i.on = !i.on;
                if i.on && self.view.hex {
                    self.view.hex = false;
                }
            }
            None => self.flash(
                "I shows the picture of an image file (JPEG, PNG, GIF, WebP, TIFF, BMP or ICO)",
            ),
        }
    }

    /// The picture, scaled to fit the text area and centered in it.
    fn draw_picture(&mut self, out: &mut impl Write) -> io::Result<()> {
        // The theme picker is drawn over the text area: kitty would draw
        // the picture over the picker, so half blocks stand in meanwhile.
        if let Some(g) =
            crate::picture::graphics().filter(|_| !matches!(self.mode, Mode::Themes(_)))
        {
            return self.draw_graphic(out, g);
        }
        crate::picture::hide(out)?;
        let (cols, rows) = (self.width, self.text_rows());
        if let Some(img) = self.view.image.as_mut()
            && img
                .fitted
                .as_ref()
                .is_none_or(|(size, _)| *size != (cols, rows))
        {
            img.fitted = Some(((cols, rows), img.decoded.fit(cols, rows)));
        }
        let Some((_, picture)) = self.view.image.as_ref().and_then(|i| i.fitted.as_ref()) else {
            return Ok(());
        };
        let top = rows.saturating_sub(picture.rows.len()) / 2;
        let left = cols.saturating_sub(picture.width()) / 2;
        for y in 0..rows {
            let mut p = self.painter();
            if let Some(row) = y.checked_sub(top).and_then(|r| picture.rows.get(r)) {
                p.text(self.theme.text, &" ".repeat(left));
                crate::picture::paint(&mut p, row, self.truecolor, self.theme.text.bg);
            }
            p.finish(out, self.row(y), self.theme.text)?;
        }
        Ok(())
    }

    /// The picture at full resolution, with the terminal's image protocol.
    /// It's sent once and left on screen: only when the text area moves or
    /// changes size, or something was drawn over it, is it sent again.
    fn draw_graphic(
        &mut self,
        out: &mut impl Write,
        g: crate::picture::Graphics,
    ) -> io::Result<()> {
        let (cols, rows) = (self.width, self.text_rows());
        let key: GraphicKey = (
            self.left,
            self.top,
            cols,
            rows,
            crate::picture::cell_pixels(),
        );
        let first_row = self.row(0);
        let Some(img) = self.view.image.as_mut() else {
            return Ok(());
        };
        if img.sent == Some((key, crate::picture::epoch())) {
            return Ok(());
        }
        if img.graphic.as_ref().is_none_or(|(k, _)| *k != key) {
            img.graphic = Some((key, img.decoded.graphic(g, cols, rows, key.4)));
        }
        crate::picture::hide(out)?;
        for y in 0..rows {
            Painter::new_at(self.left, cols).finish(out, first_row + y, self.theme.text)?;
        }
        let Some((_, graphic)) = self.view.image.as_ref().and_then(|i| i.graphic.as_ref()) else {
            return Ok(());
        };
        let x = self.left + cols.saturating_sub(graphic.cells.0) / 2;
        let y = first_row + rows.saturating_sub(graphic.cells.1) / 2;
        queue!(out, cursor::MoveTo(x as u16, y as u16))?;
        graphic.send(out)?;
        if let Some(img) = self.view.image.as_mut() {
            img.sent = Some((key, crate::picture::epoch()));
        }
        Ok(())
    }

    fn fresh_view(&self) -> View {
        View::new(&self.doc, &self.opts)
    }

    pub fn options(&self) -> &Options {
        &self.opts
    }

    /// Path of the file being viewed, if it is a real file.
    pub fn current_path(&self) -> Option<&std::path::Path> {
        if !self.stack.is_empty() {
            return None;
        }
        match &self.slots[self.cur].source {
            Source::Path(p) => Some(p),
            Source::Stdin => None,
        }
    }

    /// What's being viewed when there's no file path for it.
    fn pathless(&self) -> &'static str {
        match self
            .stack
            .last()
            .and_then(|(d, _)| d.archive.as_ref())
            .map(|a| a.kind)
        {
            None if self.stack.is_empty() => "Standard input",
            Some(crate::archive::Kind::Data(_)) => "A part of a data file",
            _ => "A file inside an archive",
        }
    }

    /// Says why a file that looked like a data file is shown as it is.
    fn show_note(&mut self) {
        if let Some(n) = self.doc.note.clone() {
            self.error(n);
        }
    }

    fn open_browser(&mut self) {
        let (dir, name) = match self.current_path() {
            Some(p) => {
                let p = crate::paths::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                (
                    p.parent()
                        .map(|d| d.to_path_buf())
                        .unwrap_or_else(|| ".".into()),
                    name,
                )
            }
            None => (".".into(), None),
        };
        self.want_browser = Some((dir, name));
        self.quit = true;
    }

    /// Opens the current file in the OS's default application.
    fn open_external(&mut self) {
        let Some(p) = self.current_path().map(std::path::Path::to_path_buf) else {
            return self.error(format!(
                "{} has no file to open in another application",
                self.pathless()
            ));
        };
        self.message = Some(crate::external::open_message(&p, &file_label(&p), false));
    }

    /// Opens this file in the default web browser (or `$BROWSER`).
    fn open_web(&mut self) {
        let Some(p) = self.current_path().map(std::path::Path::to_path_buf) else {
            return self.error(format!(
                "{} has no file to open in a web browser",
                self.pathless()
            ));
        };
        self.message = Some(crate::external::open_message(&p, &file_label(&p), true));
    }

    /// Asks the caller to run the editor on this file, warning first (and
    /// needing a second press) if it doesn't look like text.
    fn request_edit(&mut self, warned: Option<PathBuf>) {
        let Some(p) = self.current_path().map(std::path::Path::to_path_buf) else {
            return self.error(format!("{} has no file to edit", self.pathless()));
        };
        match crate::external::edit_check(&p, &file_label(&p), warned.as_deref(), 'V') {
            Ok(()) => self.want_edit = Some(p),
            Err((m, warning)) => {
                self.error(m);
                if warning {
                    self.edit_warned = Some(p);
                }
            }
        }
    }

    /// After the editor exits: reloads the file, keeping the place.
    pub fn edited(&mut self, result: std::io::Result<std::process::ExitStatus>) {
        if let Some(m) = crate::external::editor_error(&result) {
            self.error(m);
            if result.is_err() {
                return;
            }
        }
        self.full_redraw = true;
        let line = self.view.top_line + 1;
        let source = &self.slots[self.cur].source;
        match if self.opts.follow {
            source.load()
        } else {
            source.open()
        } {
            Ok(doc) => {
                self.view = View::new(&doc, &self.opts);
                self.doc = doc;
                self.playing = None;
                self.attach_image();
                self.attach_wave();
                self.invalidate_layout();
                self.goto_line(line);
                self.show_note();
                if self.message.is_none() {
                    self.flash(format!("Reloaded {}", self.doc.name));
                }
            }
            Err(e) => self.error(format!("{}: {e}", self.doc.name)),
        }
    }

    /// Switches between table and plain text view.
    fn toggle_table(&mut self) {
        self.view.hscroll = 0;
        if self.view.table.take().is_some() {
            self.flash("Text view");
            return self.normalize();
        }
        let Some(format) = Format::for_doc(&self.doc).or_else(|| Format::sniff(&self.doc)) else {
            return self
                .error("No columns found (looked for tab, comma, semicolon and | separators)");
        };
        self.view.hex = false;
        let t = Table::new(&self.doc, format, &|b, m| self.layout(b, m));
        self.flash(format!("Table view: {}", t.format.label));
        self.view.table = Some(t);
        self.normalize();
    }

    /// Moves the table's column cursor one column left or right.
    fn column_step(&mut self, right: bool) {
        let Some(t) = &mut self.view.table else {
            return;
        };
        let n = t.column_starts().len();
        t.cursor = if right {
            (t.cursor + 1).min(n.saturating_sub(1))
        } else {
            t.cursor.saturating_sub(1)
        };
        self.show_cursor_column();
    }

    /// Scrolls sideways, as little as possible and by whole columns, so the
    /// cursor's column is on screen.
    fn show_cursor_column(&mut self) {
        let tw = self.text_width();
        let Some(t) = &self.view.table else { return };
        let starts = t.column_starts();
        if starts.is_empty() {
            return;
        }
        let c = t.cursor.min(starts.len() - 1);
        let (s, e) = (starts[c], starts[c] + t.column_width(c));
        let pin = t.pin && starts.len() > 2;
        let pw = starts.get(1).copied().unwrap_or(0);
        let visible = |x: usize| {
            if c == 0 {
                return x == 0 || (pin && x >= pw);
            }
            // With the first column pinned, the rest of the screen shows
            // from `x` on.
            let room = if pin && x >= pw {
                tw.saturating_sub(pw)
            } else {
                tw
            };
            s >= x && e <= x + room
        };
        if visible(self.view.hscroll) {
            return;
        }
        self.view.hscroll = if s < self.view.hscroll {
            // Pinned, scrolling to the second column looks like not scrolling.
            if pin && s <= pw { 0 } else { s }
        } else {
            starts.iter().copied().find(|&x| visible(x)).unwrap_or(s)
        };
    }

    /// The table's selected column (0-based).
    fn current_column(&self) -> Option<usize> {
        self.view.table.as_ref().map(|t| t.cursor)
    }

    // ------------------------------------------------------- filter and sort

    /// The original line number of shown line `i`.
    fn orig_line(&self, i: usize) -> usize {
        match &self.view.derived {
            Some(d) => d.map.get(i).copied().unwrap_or(i),
            None => i,
        }
    }

    /// Filters and sorts in effect.
    fn ops(&self) -> Vec<Op> {
        self.view
            .derived
            .as_ref()
            .map(|d| d.ops.clone())
            .unwrap_or_default()
    }

    /// Shows the original document with `ops` applied (none: the original
    /// itself). Returns false, changing nothing, on an error or if a filter
    /// leaves no rows.
    fn set_ops(&mut self, ops: Vec<Op>) -> bool {
        // Filtering and sorting look at every line.
        if self.view.derived.is_none() && !ops.is_empty() && !self.count_lines(usize::MAX) {
            return false;
        }
        let (base, base_view) = match &self.view.derived {
            Some(d) => (&d.base, &d.base_view),
            None => (&self.doc, &self.view),
        };
        let header = base_view.table.as_ref().and_then(|t| t.header);
        let lines = if ops.is_empty() {
            Vec::new()
        } else {
            let progress = |&(what, done, total): &(&str, usize, usize)| {
                format!("{what}, {}%", done * 100 / total.max(1))
            };
            let mut stop = crate::preprocess::stopper(base.name.clone(), progress);
            match rows::apply(
                base,
                base_view.table.as_ref(),
                &ops,
                self.row_limits,
                &mut stop,
            ) {
                Ok(l) if ops.iter().any(Op::is_filter) && l.iter().all(|&i| Some(i) == header) => {
                    self.error("No lines match");
                    return false;
                }
                Ok(l) => l,
                Err(rows::Failed::Stopped) => {
                    self.flash("Stopped");
                    return false;
                }
                Err(rows::Failed::Error(e)) => {
                    self.error(e);
                    return false;
                }
            }
        };
        let top = self.orig_line(self.view.top_line);
        let hscroll = self.view.hscroll;
        // Table settings as they are now, which may differ from the original's.
        let shown = self
            .view
            .table
            .as_ref()
            .map(|t| (t.cursor, t.colors, t.pin));
        let carry = |t: &mut Table| {
            if let Some((cursor, colors, pin)) = shown {
                (t.cursor, t.colors, t.pin) = (cursor, colors, pin);
            }
        };
        let (base, mut base_view) = match self.view.derived.take() {
            Some(d) => (d.base, d.base_view),
            None => (
                std::mem::replace(&mut self.doc, Document::from_bytes("", Vec::new())),
                std::mem::take(&mut self.view),
            ),
        };
        // The waveform stays, whichever rows of the table are shown.
        let wave = base_view.wave.take().or_else(|| self.view.wave.take());
        self.view.cur_match = None;
        self.opts.follow = false;
        self.invalidate_layout();
        if ops.is_empty() {
            base_view.top_line = top;
            base_view.top_sub = 0;
            base_view.hscroll = hscroll;
            base_view.cur_match = None;
            if let Some(t) = &mut base_view.table {
                carry(t);
            }
            self.doc = base;
            self.view = base_view;
            self.view.wave = wave;
            self.normalize();
            return true;
        }
        let doc = rows::build(&base, &lines);
        let mut view = View::new(&doc, &self.opts);
        view.hex = false;
        view.ansi = base_view.ansi;
        view.hscroll = hscroll;
        let (enc, tab, ansi) = (self.opts.encoding, self.opts.tab, view.ansi);
        view.table = base_view.table.as_ref().map(|t| {
            let mut nt = Table::new(&doc, t.format, &|b: &[u8], m| {
                encoding::layout(b, enc, tab, m, ansi)
            });
            carry(&mut nt);
            nt
        });
        if base.archive.is_some() {
            view.row = first_row(&doc, view.table.as_ref());
        }
        // A new sort starts at the top; a filter stays near the same place.
        view.top_line = if matches!(ops.last(), Some(Op::Sort { .. })) {
            0
        } else {
            lines
                .partition_point(|&l| l < top)
                .min(lines.len().saturating_sub(1))
        };
        view.derived = Some(Box::new(Derived {
            base,
            base_view,
            ops,
            map: lines,
        }));
        (view.wave, view.wave_tried) = (wave, true);
        self.doc = doc;
        self.view = view;
        self.normalize();
        true
    }

    /// `&`: shows only matching lines (`!` first: not matching); empty
    /// input shows all lines again. A sort stays in effect.
    fn apply_filter(&mut self, input: &str) {
        let mut ops: Vec<Op> = self.ops().into_iter().filter(|o| !o.is_filter()).collect();
        if input.is_empty() {
            if !self.ops().iter().any(Op::is_filter) {
                return;
            }
            // All the lines may be too many to sort: show them in file
            // order then, rather than keep the filter.
            let total = self
                .view
                .derived
                .as_ref()
                .map_or(0, |d| d.base.line_count());
            let unsorted = !ops.is_empty() && total > self.row_limits.sorted;
            if unsorted {
                ops.clear();
            }
            if self.set_ops(ops) {
                let order = if unsorted {
                    ", in file order (too many to sort)"
                } else {
                    ""
                };
                self.flash(format!(
                    "Filter off: all {} lines{order}",
                    self.doc.line_count()
                ));
            }
            return;
        }
        let op = match Op::filter(input, self.opts.regex) {
            Ok(op) => op,
            Err(e) => return self.error(format!("Bad pattern: {e}")),
        };
        self.history.retain(|h| h != input);
        self.history.push(input.to_string());
        ops.insert(0, op.clone());
        if self.set_ops(ops) {
            let total = self
                .view
                .derived
                .as_ref()
                .map_or(0, |d| d.base.line_count());
            let header = usize::from(self.view.table.as_ref().is_some_and(|t| t.header.is_some()));
            let shown = self.view.derived.as_ref().map_or(0, |d| d.map.len()) - header;
            self.flash(format!(
                "Showing {shown} of {total} lines: {} (& then Enter shows all)",
                op.label()
            ));
        }
    }

    /// `>` / `<`: sorts table rows by the column at the left edge; the same
    /// key on the same column again restores the file's order.
    fn sort_by_column(&mut self, desc: bool) {
        let Some(col) = self.current_column().filter(|_| !self.view.hex) else {
            return self.error("Sorting works in table view (D): ←/→ pick the column");
        };
        let mut ops: Vec<Op> = self.ops();
        let same = ops.contains(&Op::Sort { col, desc });
        ops.retain(|o| o.is_filter());
        if same {
            if self.set_ops(ops) {
                self.flash("Rows in file order");
            }
            return;
        }
        ops.push(Op::Sort { col, desc });
        if self.set_ops(ops) {
            let t = self.view.table.as_ref().expect("table view");
            let name = t
                .column_name(&self.doc, col)
                .map_or(String::new(), |n| format!(" ({n})"));
            let dir = if desc {
                "descending (> ascending"
            } else {
                "ascending (< descending"
            };
            self.flash(format!(
                "Sorted by column {}{name}, {dir}, same key again for file order)",
                col + 1
            ));
        }
    }

    // ------------------------------------------------------- copy and info

    /// `y`: copies the line with the current match, or the top line; `Y`:
    /// the file's path. Uses the terminal's clipboard (OSC 52), which works
    /// over SSH too.
    fn copy(&mut self, path: bool) {
        if path {
            let Some(p) = self.current_path() else {
                return self.error(format!("{} has no path to copy", self.pathless()));
            };
            let p = crate::paths::canonicalize(p)
                .unwrap_or_else(|_| p.to_path_buf())
                .display()
                .to_string();
            self.flash(format!("Copied {p}"));
            self.clipboard = Some(p);
            return;
        }
        let line = match self.view.cur_match {
            Some((s, _)) if !self.view.hex => {
                let l = self.doc.line_of_offset(s);
                if l >= self.view.top_line && l <= self.view.bottom_line {
                    l
                } else {
                    self.view.top_line
                }
            }
            _ => self.view.top_line,
        };
        let text = self.doc.line(line).1;
        let bytes: &[u8] = &text;
        let bytes = if self.view.ansi {
            encoding::strip_ansi(bytes)
        } else {
            bytes.to_vec()
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        self.flash(format!(
            "Copied line {} ({} characters)",
            self.orig_line(line) + 1,
            text.chars().count()
        ));
        self.clipboard = Some(text);
    }

    /// Lines of the `=` file information page.
    fn info_lines(&self) -> Vec<String> {
        let (doc, view) = match &self.view.derived {
            Some(d) => (&d.base, &d.base_view),
            None => (&self.doc, &self.view),
        };
        let mut v = vec!["FILE INFORMATION".to_string(), String::new()];
        let mut row = |k: &str, val: String| v.push(format!("  {k:<14}{val}"));
        row("Name", doc.name.clone());
        let path = self
            .current_path()
            .map(|p| crate::paths::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
        if let Some(p) = &path {
            row("Path", p.display().to_string());
            if let Ok(m) = std::fs::metadata(p) {
                row(
                    "Size",
                    format!(
                        "{} bytes ({})",
                        m.len(),
                        crate::browser::human_size(m.len())
                    ),
                );
                if let Ok(t) = m.modified() {
                    let t: chrono::DateTime<chrono::Local> = t.into();
                    row("Modified", t.format("%Y-%m-%d %H:%M:%S").to_string());
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    row(
                        "Permissions",
                        crate::usage::mode_string(m.permissions().mode()),
                    );
                    use std::os::unix::fs::MetadataExt;
                    row("Owner", crate::owners::owner_group(m.uid(), m.gid()));
                }
            }
        } else if let Some((outer, _)) = self.stack.last() {
            row("Inside", outer.name.clone());
        } else {
            row("Source", "standard input".into());
        }
        if let Some(f) = &doc.filter {
            row(
                "Preprocessor",
                format!("{f} ({} bytes of output)", doc.len()),
            );
        }
        if let Some(c) = &doc.converted {
            row(
                "Converted",
                format!(
                    "from {} to text by lyst ({} bytes of text)",
                    c.from,
                    doc.len()
                ),
            );
            for (label, value) in &c.details {
                row(label, value.clone());
            }
        }
        if let Some(r) = &doc.reformatted {
            let size = crate::compress::size;
            row(
                "Reformatted",
                format!(
                    "{}, indented by lyst ({} → {}; P shows it as it is)",
                    r.kind.label(),
                    size(r.original.len() as u64),
                    size(doc.len() as u64)
                ),
            );
        }
        // Compression sizes are the file's, not the reformatted text's.
        let file = doc.reformatted.as_ref().map_or(doc, |r| &*r.original);
        if let Some((codec, packed)) = file.compressed {
            let size = crate::compress::size;
            if let Some(g) = file.bgzf() {
                let blocks = g.blocks();
                row(
                    "Compression",
                    format!(
                        "{}, {blocks} blocks, {} → {}",
                        codec.label(),
                        size(packed),
                        size(file.len() as u64)
                    ),
                );
            } else if file.archive.is_none() && file.table.is_none() {
                row(
                    "Compression",
                    format!(
                        "{}, {} → {}",
                        codec.label(),
                        size(packed),
                        size(file.len() as u64)
                    ),
                );
            } else {
                row(
                    "Compression",
                    format!("{}, {}", codec.label(), size(packed)),
                );
            }
        }
        let lines = doc.line_count();
        row(
            "Lines",
            if doc.indexed() {
                lines.to_string()
            } else {
                format!("at least {lines} (still counting)")
            },
        );
        let sample = &*doc.head(1 << 20);
        let lf = memchr::memchr_iter(b'\n', sample).count();
        let crlf = memchr::memmem::find_iter(sample, b"\r\n").count();
        row(
            "Line endings",
            match (lf, crlf) {
                (0, _) => "none".into(),
                (n, c) if c == n => "CRLF (Windows)".into(),
                (_, 0) => "LF (Unix)".into(),
                _ => "mixed LF and CRLF".into(),
            },
        );
        row(
            "Encoding",
            format!("{} (E cycles)", self.opts.encoding.label()),
        );
        let kind = if let Some(a) = &doc.archive {
            a.kind.describe()
        } else if let Some((_, about)) = &doc.table {
            about.clone()
        } else if doc.looks_binary() {
            "binary".to_string()
        } else if let Some(t) = &view.table {
            format!(
                "{} table, {} columns",
                t.format.label,
                t.column_starts().len()
            )
        } else if let Some(h) = &view.hl {
            format!("{} text", h.name())
        } else {
            "text".to_string()
        };
        row("Type", kind);
        // From the file's own first bytes, so a compressed file read through
        // a preprocessor still shows as compressed.
        let head = path
            .as_deref()
            .and_then(|p| crate::external::file_head(p, HEAD).ok())
            .unwrap_or_else(|| doc.head(HEAD).into_owned());
        row("MIME type", mime_type(&head));
        if view.ansi {
            row("Colors", "ANSI escapes (C toggles)".into());
        }
        if let Some(d) = &self.view.derived {
            for op in &d.ops {
                row("Showing", op.label());
            }
            row("Shown", format!("{} of {lines} lines", d.map.len()));
        }
        v
    }

    /// Lines of the help or info page.
    fn page_lines(&self) -> Vec<String> {
        match self.mode {
            Mode::Info { .. } => self.info_lines(),
            _ => HELP.lines().map(String::from).collect(),
        }
    }

    pub fn set_search(&mut self, pattern: &str) {
        match Search::new(pattern, self.opts.regex) {
            Ok(s) => {
                self.history.push(pattern.to_string());
                self.search = Some(s);
                self.find(Dir::Forward, false);
            }
            Err(e) => self.error(e),
        }
    }

    /// Goes to line `n` (1-based) of the file. While filtered or sorted, the
    /// first shown line at or after it.
    pub fn goto_line(&mut self, n: usize) {
        if self.view.derived.is_none() {
            self.count_lines(n);
        }
        let n = match &self.view.derived {
            Some(d) => d.map.partition_point(|&l| l < n.saturating_sub(1)) + 1,
            None => n,
        };
        self.view.top_line = n.saturating_sub(1).min(self.doc.line_count() - 1);
        self.view.top_sub = 0;
    }

    // ---------------------------------------------------------------- geometry

    /// The rows between the bars, for the text and what's above it.
    fn area_rows(&self) -> usize {
        let bars = if self.chrome { 2 } else { 0 };
        self.height.saturating_sub(bars).max(1)
    }

    /// The rows of text.
    fn text_rows(&self) -> usize {
        self.area_rows().saturating_sub(self.wave_rows()).max(1)
    }

    /// A painter for a row of the text area.
    fn painter(&self) -> Painter {
        Painter::new_at(self.left, self.width)
    }

    /// The screen row of row `y` of the text area.
    fn row(&self, y: usize) -> usize {
        self.area_top() + self.wave_rows() + y
    }

    /// The first screen row between the bars.
    fn area_top(&self) -> usize {
        self.top + usize::from(self.chrome)
    }

    fn gutter_width(&self) -> usize {
        if self.opts.numbers && !self.view.hex {
            let count = self
                .view
                .derived
                .as_ref()
                .map_or(self.doc.line_count(), |d| d.base.line_count());
            count.to_string().len() + 1
        } else {
            0
        }
    }

    fn text_width(&self) -> usize {
        self.width.saturating_sub(self.gutter_width()).max(1)
    }

    fn hex_rows(&self) -> usize {
        self.doc.len().div_ceil(16).max(1)
    }

    /// Whether long lines wrap. Never in table view, which scrolls by column.
    fn wrap(&self) -> bool {
        self.opts.wrap && self.view.table.is_none()
    }

    /// The table view's header is pinned to the top row once scrolled past.
    fn sticky_header(&self) -> Option<usize> {
        self.view
            .table
            .as_ref()?
            .header
            .filter(|&h| h < self.view.top_line)
    }

    fn layout(&self, line: &[u8], max_cols: usize) -> Vec<Cell> {
        encoding::layout(
            line,
            self.opts.encoding,
            self.opts.tab,
            max_cols,
            self.view.ansi,
        )
    }

    fn row_count(&mut self, i: usize) -> usize {
        if let Some(&n) = self.wrap_cache.get(&i) {
            return n;
        }
        let cells = self.layout(&self.doc.line(i).1, usize::MAX);
        let n = encoding::wrap_rows(&cells, self.text_width()).len();
        if self.wrap_cache.len() > 50_000 {
            self.wrap_cache.clear();
        }
        self.wrap_cache.insert(i, n);
        n
    }

    /// Topmost position that still fills the screen to the end of the file.
    fn end_position(&mut self) -> (usize, usize) {
        let rows = self.text_rows();
        if !self.wrap() {
            let count = self.doc.line_count();
            // Leave room for a pinned header so the last row stays visible.
            let pinned =
                self.view.table.as_ref().is_some_and(|t| t.header.is_some()) && count > rows;
            return (
                count.saturating_sub(rows - usize::from(pinned && rows > 1)),
                0,
            );
        }
        let mut need = rows;
        let mut line = self.doc.line_count() - 1;
        loop {
            let n = self.row_count(line);
            if n >= need {
                return (line, n - need);
            }
            need -= n;
            if line == 0 {
                return (0, 0);
            }
            line -= 1;
        }
    }

    /// Keeps the view position valid after any change.
    fn normalize(&mut self) {
        if self.view.hex {
            let max = self.hex_rows().saturating_sub(self.text_rows());
            self.view.hex_top = self.view.hex_top.min(max);
            return;
        }
        // Lines to two screens past the top, so moving a page finds them.
        self.count_lines(self.view.top_line.saturating_add(2 * self.text_rows() + 2));
        let last = self.doc.line_count() - 1;
        self.view.top_line = self.view.top_line.min(last);
        if !self.wrap() {
            self.view.top_sub = 0;
        } else {
            let rows = self.row_count(self.view.top_line);
            self.view.top_sub = self.view.top_sub.min(rows - 1);
        }
        let end = self.end_position();
        if (self.view.top_line, self.view.top_sub) > end {
            (self.view.top_line, self.view.top_sub) = end;
        }
    }

    /// Counts the document's lines until there are `n` (all of them for
    /// `usize::MAX`). If that takes a while it shows progress, and Esc stops
    /// it: false then.
    fn count_lines(&mut self, n: usize) -> bool {
        if self.doc.indexed() || self.doc.line_count() >= n {
            return true;
        }
        let mut stop = crate::preprocess::stopper(self.doc.name.clone(), counting);
        let counted = self.doc.index_lines(n, &mut stop);
        if !counted {
            self.flash("Stopped counting lines");
        }
        counted
    }

    /// Counts the document's lines as far as byte `off`, like `count_lines`.
    fn count_to(&mut self, off: usize) -> bool {
        if self.doc.indexed() || self.doc.indexed_bytes() > off {
            return true;
        }
        let mut stop = crate::preprocess::stopper(self.doc.name.clone(), counting);
        let counted = self.doc.index_to(off, &mut stop);
        if !counted {
            self.flash("Stopped counting lines");
        }
        counted
    }

    /// Whether lines are still being counted, a piece each `tick`.
    pub fn waiting(&self) -> bool {
        !self.doc.indexed() || self.wave_filling() || self.playing.is_some()
    }

    fn invalidate_layout(&mut self) {
        self.wrap_cache.clear();
    }

    pub fn resize(&mut self, w: u16, h: u16) {
        self.width = w as usize;
        self.height = h as usize;
        self.invalidate_layout();
    }

    /// Byte range currently on screen.
    fn visible_range(&self) -> (usize, usize) {
        if self.view.hex {
            let start = self.view.hex_top * 16;
            let end = (start + self.text_rows() * 16).min(self.doc.len());
            (start, end)
        } else {
            let bottom = self.view.bottom_line.max(self.view.top_line);
            (
                self.doc.line_start(self.view.top_line),
                self.doc.line_end(bottom),
            )
        }
    }

    fn top_offset(&self) -> usize {
        self.visible_range().0
    }

    fn jump_to_offset(&mut self, off: usize, context: usize) {
        if self.view.hex {
            self.view.hex_top = (off / 16).saturating_sub(context);
        } else {
            self.view.top_line = self.doc.line_of_offset(off).saturating_sub(context);
            self.view.top_sub = 0;
        }
    }

    // --------------------------------------------------------------- scrolling

    fn scroll_down(&mut self, mut n: usize) {
        if self.view.hex {
            self.view.hex_top += n;
        } else if !self.wrap() {
            self.view.top_line += n;
        } else {
            while n > 0 {
                let rows = self.row_count(self.view.top_line);
                let avail = rows - 1 - self.view.top_sub.min(rows - 1);
                if avail >= n {
                    self.view.top_sub += n;
                    break;
                }
                if self.view.top_line + 1 >= self.doc.line_count() {
                    break;
                }
                n -= avail + 1;
                self.view.top_line += 1;
                self.view.top_sub = 0;
            }
        }
        self.normalize();
    }

    fn scroll_up(&mut self, mut n: usize) {
        if self.view.hex {
            self.view.hex_top = self.view.hex_top.saturating_sub(n);
        } else if !self.wrap() {
            self.view.top_line = self.view.top_line.saturating_sub(n);
        } else {
            while n > 0 {
                if self.view.top_sub >= n {
                    self.view.top_sub -= n;
                    break;
                }
                n -= self.view.top_sub;
                self.view.top_sub = 0;
                if self.view.top_line == 0 {
                    break;
                }
                self.view.top_line -= 1;
                self.view.top_sub = self.row_count(self.view.top_line) - 1;
                n -= 1;
            }
        }
    }

    fn go_top(&mut self) {
        self.view.top_line = 0;
        self.view.top_sub = 0;
        self.view.hex_top = 0;
    }

    fn go_end(&mut self) {
        self.view.hex_top = usize::MAX;
        self.view.top_line = usize::MAX;
        self.normalize();
        if !self.view.hex {
            (self.view.top_line, self.view.top_sub) = self.end_position();
        }
    }

    // --------------------------------------------------------------- messages

    pub(crate) fn flash(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), false));
    }

    pub(crate) fn error(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), true));
    }

    // --------------------------------------------------------------- archives

    /// The archive behind the listing shown, also while it's filtered or sorted.
    fn archive_index(&self) -> Option<std::sync::Arc<crate::archive::Index>> {
        match &self.view.derived {
            Some(d) => d.base.archive.clone(),
            None => self.doc.archive.clone(),
        }
    }

    /// First and last entry lines of the listing shown, when its row cursor is on.
    fn listing_rows(&self) -> Option<(usize, usize)> {
        if self.view.hex || self.view.row.is_none() {
            return None;
        }
        let first = self.view.table.as_ref()?.header.map_or(0, |h| h + 1);
        let last = self.doc.line_count().checked_sub(1)?;
        (first <= last).then_some((first, last))
    }

    /// Moves the row cursor of an archive listing, or opens its entry.
    /// Returns false for keys it leaves to the usual handling.
    fn listing_key(&mut self, code: KeyCode, page: usize) -> bool {
        let Some((first, last)) = self.listing_rows() else {
            return false;
        };
        let row = self.view.row.unwrap_or(first);
        let to = match code {
            KeyCode::Up | KeyCode::Char('k') => row.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => row + 1,
            KeyCode::PageUp | KeyCode::Char('b') => row.saturating_sub(page),
            KeyCode::PageDown | KeyCode::Char(' ') => row + page,
            KeyCode::Home | KeyCode::Char('g') => first,
            KeyCode::End | KeyCode::Char('G') => last,
            KeyCode::Enter => {
                self.open_entry();
                return true;
            }
            _ => return false,
        };
        self.view.row = Some(to.clamp(first, last));
        self.show_row();
        true
    }

    /// Scrolls so the row cursor is on screen.
    fn show_row(&mut self) {
        let Some(r) = self.view.row else { return };
        let rows = self.text_rows().max(1);
        self.view.top_sub = 0;
        if r < rows {
            // Near the start: show it from the top, summary included.
            self.view.top_line = 0;
            return;
        }
        if r < self.view.top_line {
            self.view.top_line = r;
        }
        // A header pinned at the top takes a line from the rows below it.
        let pinned = usize::from(self.sticky_header().is_some());
        if r >= self.view.top_line + rows - pinned {
            let header = usize::from(self.view.table.as_ref().is_some_and(|t| t.header.is_some()));
            self.view.top_line = r + 1 - (rows - header).max(1);
        }
    }

    /// Enter in a listing: shows the selected file (or, for an archive
    /// inside the archive, its listing). X returns here.
    fn open_entry(&mut self) {
        use crate::archive::{Contents, Origin};
        let (Some(index), Some(row)) = (self.archive_index(), self.view.row) else {
            return;
        };
        let Some(entry) = index.entry_at(self.orig_line(row)) else {
            return;
        };
        let place = index.entries.iter().position(|x| std::ptr::eq(x, entry));
        let entry = match index.resolve(entry) {
            Ok(e) => e.clone(),
            Err(m) => return self.error(m),
        };
        let listing_name = match &self.view.derived {
            Some(d) => d.base.name.clone(),
            None => self.doc.name.clone(),
        };
        let noun = index.kind.noun();
        let name = format!("{listing_name}/{}", entry.name.trim_start_matches('/'));
        let (idx, e) = (index.clone(), entry.clone());
        let opened = crate::preprocess::with_progress("Opening", &entry.name, move |c| {
            crate::archive::open(&idx, &e, c)
        });
        let mut note = None;
        // Where the file's bytes are, to show it as a picture if it's an image.
        let mut source = None;
        let doc = opened.and_then(|r| r).and_then(|contents| match contents {
            Contents::Bytes(b) if index.kind.noun() == "archive" && might_contain(&b) => {
                let origin = Origin::Bytes(b.into());
                source = Some(origin.clone());
                let found = special(&name, &origin, None, &mut note)?;
                Ok(found.unwrap_or_else(|| {
                    let Origin::Bytes(b) = origin else {
                        unreachable!()
                    };
                    Document::from_bytes(name.clone(), b.to_vec())
                }))
            }
            Contents::Bytes(b) => Ok(Document::from_bytes(name.clone(), b)),
            Contents::Range { path, start, len } => {
                let origin = Origin::File {
                    path: path.clone(),
                    start,
                    len,
                };
                source = Some(origin.clone());
                match special(&name, &origin, None, &mut note)? {
                    Some(d) => Ok(d),
                    None => Document::open_range(name.clone(), &path, start, len),
                }
            }
            c => Ok(data_document(&name, c).expect("a table or listing")),
        });
        let mut doc = match doc {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return self.flash("Canceled"),
            Err(e) => return self.error(format!("{}: {e}", entry.name)),
        };
        doc.note = note.or(doc.note);
        let doc = auto_reformat(doc);
        let mut view = View::new(&doc, &self.opts);
        view.entry = place;
        let sound = source
            .clone()
            .filter(|_| doc.table.is_some() && view.table.is_some());
        if self.chrome
            && let Some(origin) = source.filter(is_image)
        {
            view.image_tried = true;
            view.image = self.picture_from(&entry.name, origin);
        }
        view.wave_tried = true;
        if let Some(origin) = sound {
            view.wave = crate::waveform::Waveform::start(origin, u64::MAX);
        }
        let outer = (
            std::mem::replace(&mut self.doc, doc),
            std::mem::replace(&mut self.view, view),
        );
        self.stack.push(outer);
        self.check_sound();
        self.invalidate_layout();
        if self.view.hex && !self.opts.hex {
            self.flash(format!(
                "Binary file: showing hex (H to toggle) · X returns to the {noun}"
            ));
        } else {
            self.flash(format!("{} · X returns to the {noun}", entry.name));
        }
        self.show_note();
    }

    /// The files to turn through from one opened from an archive: a comic
    /// book's pages in reading order, or else the files as listed.
    fn page_order(&self) -> Vec<usize> {
        let Some(index) = self.stack.last().and_then(|(d, _)| d.archive.as_ref()) else {
            return Vec::new();
        };
        let outer = &self.stack.last().unwrap().0.name;
        let place =
            |e: &crate::archive::Entry| index.entries.iter().position(|x| std::ptr::eq(x, e));
        if crate::comic::is_comic(outer, index) {
            crate::comic::pages(index)
                .into_iter()
                .filter_map(place)
                .collect()
        } else {
            (0..index.entries.len())
                .filter(|&i| !index.entries[i].is_dir)
                .collect()
        }
    }

    /// `]` or `[` on a file taken from an archive, or PgDn or PgUp on a
    /// picture taken from one: shows the next or previous file (`step` 1 or
    /// -1). False when not on a file from an archive.
    fn turn_page(&mut self, step: isize) -> bool {
        if self.stack.is_empty() {
            return false;
        }
        let Some(cur) = self.view.entry else {
            return false;
        };
        let order = self.page_order();
        let at = order.iter().position(|&i| i == cur);
        let Some(&target) = at
            .and_then(|a| a.checked_add_signed(step))
            .and_then(|t| order.get(t))
        else {
            let what = match self.stack.last() {
                Some((d, _))
                    if d.archive
                        .as_ref()
                        .is_some_and(|i| crate::comic::is_comic(&d.name, i)) =>
                {
                    "page"
                }
                _ => "file",
            };
            self.flash(format!(
                "This is the {} {what}",
                if step > 0 { "last" } else { "first" }
            ));
            return true;
        };
        // Back to the listing, onto the row of the page wanted, and open it.
        let Some(index) = self.stack.last().and_then(|(d, _)| d.archive.clone()) else {
            return false;
        };
        self.leave_member();
        let rows = self.doc.line_count();
        let wanted = &index.entries[target];
        let row = (0..rows).find(|&r| {
            index
                .entry_at(self.orig_line(r))
                .is_some_and(|e| std::ptr::eq(e, wanted))
        });
        match row {
            Some(r) => {
                self.view.row = Some(r);
                self.show_row();
                self.open_entry();
            }
            None => self.flash(format!(
                "{} isn't in the listing as it's shown",
                wanted.name
            )),
        }
        true
    }

    /// X or Esc inside an archive: back to the listing, as it was left.
    /// False when not inside one.
    fn leave_member(&mut self) -> bool {
        let Some((doc, view)) = self.stack.pop() else {
            return false;
        };
        self.doc = doc;
        self.view = view;
        self.playing = None;
        self.invalidate_layout();
        true
    }

    // ------------------------------------------------------------------ files

    fn switch_file(&mut self, idx: usize) {
        if idx == self.cur || idx >= self.slots.len() {
            return;
        }
        while self.leave_member() {}
        let (doc, view) = match self.slots[idx].parked.take() {
            Some(p) => p,
            None => match self.slots[idx].source.open() {
                Ok(d) => {
                    let v = View::new(&d, &self.opts);
                    (d, v)
                }
                Err(e) => {
                    let name = match &self.slots[idx].source {
                        Source::Stdin => "<stdin>".to_string(),
                        Source::Path(p) => p.display().to_string(),
                    };
                    self.error(format!("{name}: {e}"));
                    return;
                }
            },
        };
        let old_doc = std::mem::replace(&mut self.doc, doc);
        let mut old_view = std::mem::replace(&mut self.view, view);
        self.playing = None;
        if old_view
            .wave
            .as_ref()
            .is_some_and(crate::waveform::Waveform::decoding)
        {
            // Not worth decoding unseen: it starts again on coming back.
            (old_view.wave, old_view.wave_tried) = (None, false);
        }
        self.slots[self.cur].parked = Some((old_doc, old_view));
        self.cur = idx;
        self.invalidate_layout();
        self.flash(format!(
            "File {} of {}: {}",
            idx + 1,
            self.slots.len(),
            self.doc.name
        ));
        self.show_note();
        self.attach_image();
        self.attach_wave();
    }

    /// Called periodically; reloads the file in follow mode.
    pub fn tick(&mut self) -> bool {
        // Count more lines while there's nothing else to do.
        let mut counting = !self.doc.indexed();
        if counting {
            self.doc.index_for(std::time::Duration::from_millis(15));
        }
        counting |= self.tick_wave();
        counting |= self.tick_sound();
        if !self.opts.follow {
            return counting;
        }
        let reloaded = self.doc.reload();
        let back = reloaded.is_ok() && std::mem::take(&mut self.follow_missing);
        if back {
            self.flash(format!("{} is back", self.doc.name));
        }
        match reloaded {
            Ok(Reload::Unchanged) => back || counting,
            Ok(how) => {
                if how == Reload::Replaced {
                    // Lines and offsets from the old contents don't apply:
                    // find the table's header again, keeping its settings.
                    self.view.cur_match = None;
                    if let Some(old) = self.view.table.take() {
                        let mut t = Table::new(&self.doc, old.format, &|b, m| self.layout(b, m));
                        (t.colors, t.pin, t.cursor) = (old.colors, old.pin, old.cursor);
                        self.view.table = Some(t);
                    }
                }
                self.invalidate_layout();
                if let Some(h) = &mut self.view.hl {
                    h.reset();
                }
                self.go_end();
                true
            }
            // Log rotation can leave the name missing for a moment: keep
            // showing what was there and keep looking for the new file.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if self.follow_missing {
                    return false;
                }
                self.follow_missing = true;
                self.flash(format!(
                    "{} is gone; waiting for it to come back",
                    self.doc.name
                ));
                true
            }
            Err(e) => {
                self.opts.follow = false;
                self.error(format!("Follow stopped: {e}"));
                true
            }
        }
    }

    // ----------------------------------------------------------------- search

    fn find(&mut self, dir: Dir, again: bool) {
        if self.search.is_none() {
            self.error("No previous search (press F to find)");
            return;
        }
        // Only a new search sets the direction: N goes the other way
        // without changing which way n goes.
        if !again {
            self.last_dir = dir;
        }
        let (vis_start, vis_end) = self.visible_range();
        let origin = match self.view.cur_match {
            Some((s, e)) if again && s >= vis_start && s < vis_end.max(vis_start + 1) => {
                match dir {
                    Dir::Forward if e > s => e,
                    Dir::Forward => s + 1,
                    Dir::Backward => s,
                }
            }
            _ => match dir {
                Dir::Forward => vis_start,
                Dir::Backward => vis_end,
            },
        };
        let Ok(mut found) = self.search_from(dir, origin) else {
            return self.flash("Search stopped");
        };
        let wrapped = found.is_none();
        if wrapped {
            let Ok(again) = self.search_from(
                dir,
                if dir == Dir::Forward {
                    0
                } else {
                    self.doc.len()
                },
            ) else {
                return self.flash("Search stopped");
            };
            found = again;
        }
        let Some(m) = found else {
            let p = self
                .search
                .as_ref()
                .map(|s| s.pattern.clone())
                .unwrap_or_default();
            self.error(format!("Not found: {p}"));
            return;
        };
        if wrapped {
            self.flash(match dir {
                Dir::Forward => "Search wrapped to top",
                Dir::Backward => "Search wrapped to bottom",
            });
        }
        self.view.cur_match = Some(m);
        self.reveal(m.0);
    }

    /// The next match of the search from byte `origin`, going `dir`. If
    /// that takes a while it shows progress, and Esc stops it.
    fn search_from(
        &self,
        dir: Dir,
        origin: usize,
    ) -> Result<Option<Match>, crate::search::Stopped> {
        let Some(search) = self.search.as_ref() else {
            return Ok(None);
        };
        let len = self.doc.len().max(1);
        let mut progress = crate::preprocess::stopper(self.doc.name.clone(), |&at: &usize| {
            format!("Searching, {}%", at * 100 / len)
        });
        let mut stop = |at: usize| progress(&at);
        match dir {
            Dir::Forward => search.forward_steps(&self.doc, origin, &mut stop),
            Dir::Backward => search.backward_steps(&self.doc, origin, &mut stop),
        }
    }

    /// Scrolls so that byte `off` is on screen.
    fn reveal(&mut self, off: usize) {
        let ctx = (self.text_rows() / 4).min(3);
        if self.view.hex {
            let row = off / 16;
            if row < self.view.hex_top || row >= self.view.hex_top + self.text_rows() {
                self.jump_to_offset(off, ctx);
            }
            self.normalize();
            return;
        }
        if !self.count_to(off) {
            return;
        }
        let line = self.doc.line_of_offset(off);
        if line < self.view.top_line
            || line > self.view.bottom_line
            || (line == self.view.top_line && self.view.top_sub > 0)
        {
            self.jump_to_offset(off, ctx);
        }
        if let Some((first, last)) = self.listing_rows()
            && (first..=last).contains(&line)
        {
            self.view.row = Some(line);
        }
        if let Some(t) = &self.view.table {
            let (start, text) = self.doc.line(line);
            let bytes: &[u8] = &text;
            if t.kind(line, bytes) != RowKind::Meta {
                let rel = off - start;
                let cells = t.row_cells(bytes, &|b, m| self.layout(b, m));
                if let Some(k) = cells
                    .iter()
                    .filter(|c| c.cell.byte >= rel)
                    .find_map(|c| c.col)
                {
                    self.view.table.as_mut().expect("table view").cursor = k;
                    self.show_cursor_column();
                }
                return self.normalize();
            }
        }
        if !self.wrap() {
            let (start, text) = self.doc.line(line);
            let bytes: &[u8] = &text;
            let rel = off - start;
            let cells: Vec<Cell> = match &self.view.table {
                Some(t) if t.kind(line, bytes) != RowKind::Meta => t
                    .row_cells(bytes, &|b, m| self.layout(b, m))
                    .into_iter()
                    .map(|c| c.cell)
                    .collect(),
                _ => self.layout(bytes, usize::MAX),
            };
            let col: usize = cells
                .iter()
                .take_while(|c| c.byte < rel)
                .map(|c| c.width as usize)
                .sum();
            let w = self.text_width();
            if col < self.view.hscroll || col + 1 > self.view.hscroll + w {
                self.view.hscroll = if col < w * 2 / 3 { 0 } else { col - w / 3 };
            }
        }
        self.normalize();
    }

    fn goto(&mut self, input: &str) {
        let s = input.trim();
        let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"));
        if let Some(h) = hex {
            match usize::from_str_radix(h, 16) {
                Ok(off) => self.jump_to_offset(off.min(self.doc.len()), 0),
                Err(_) => return self.error(format!("Bad offset: {s}")),
            }
        } else if let Some(p) = s.strip_suffix('%') {
            match p.trim().parse::<f64>() {
                Ok(p) => {
                    let p = p.clamp(0.0, 100.0) / 100.0;
                    if self.view.hex {
                        self.view.hex_top = ((self.hex_rows() as f64) * p) as usize;
                    } else {
                        if self.view.derived.is_none() && !self.count_lines(usize::MAX) {
                            return;
                        }
                        self.goto_line(((self.doc.line_count() as f64) * p) as usize + 1);
                    }
                }
                Err(_) => return self.error(format!("Bad percentage: {s}")),
            }
        } else {
            match s.parse::<usize>() {
                Ok(n) if self.view.hex => self.jump_to_offset(n.min(self.doc.len()), 0),
                Ok(n) => self.goto_line(n),
                Err(_) => return self.error(format!("Not a line number: {s}")),
            }
        }
        self.normalize();
    }

    // ------------------------------------------------------------------- keys

    pub fn on_key(&mut self, k: KeyEvent) {
        self.message = None;
        let warned = self.edit_warned.take();
        if matches!(k.code, KeyCode::Char('v' | 'V')) && matches!(self.mode, Mode::Normal) {
            return self.request_edit(warned);
        }
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => self.key_normal(k),
            Mode::Help { scroll } => self.key_page(k, scroll, false),
            Mode::Info { scroll } => self.key_page(k, scroll, true),
            Mode::Mark { set } => self.key_mark(k, set),
            Mode::Prompt { kind, input, hist } => self.key_prompt(k, kind, input, hist),
            Mode::Themes(mut p) => {
                let pick = p.key(k);
                self.picked(pick, p);
            }
        }
    }

    /// `K`: opens the theme picker, with the file highlighted while it's open.
    fn open_themes(&mut self) {
        let picker = ThemePicker::new(self.opts.highlight.clone());
        let mut shown = self.opts.highlight.clone();
        shown.enabled = true;
        self.set_highlight(shown);
        self.mode = Mode::Themes(Box::new(picker));
    }

    fn picked(&mut self, pick: Pick, p: Box<ThemePicker>) {
        match pick {
            Pick::Stay => self.mode = Mode::Themes(p),
            Pick::Preview => {
                match p.saved.with_theme(p.selected()) {
                    Ok(cfg) => self.set_highlight(cfg),
                    Err(e) => self.error(e),
                }
                self.mode = Mode::Themes(p);
            }
            // Highlighting stays on, as it was shown in the picker.
            Pick::Keep if p.unchanged() => self.flash(format!("Theme unchanged: {}", p.selected())),
            Pick::Keep => self.flash(format!(
                "Theme: {} (Ctrl-S saves it as the default)",
                p.selected()
            )),
            Pick::Cancel => {
                self.set_highlight(p.saved);
                self.flash("Theme unchanged");
            }
        }
    }

    /// Uses `cfg` for highlighting in every open file, so the theme
    /// follows to the next file, archive member or filtered view.
    fn set_highlight(&mut self, cfg: HlConfig) {
        fn retheme(v: &mut View, cfg: &HlConfig) {
            if let Some(h) = &mut v.hl {
                h.retheme(cfg);
            }
            if let Some(d) = &mut v.derived {
                retheme(&mut d.base_view, cfg);
            }
        }
        self.opts.highlight = cfg;
        let cfg = &self.opts.highlight;
        retheme(&mut self.view, cfg);
        for (_, v) in &mut self.stack {
            retheme(v, cfg);
        }
        for (_, v) in self.slots.iter_mut().filter_map(|s| s.parked.as_mut()) {
            retheme(v, cfg);
        }
    }

    fn key_normal(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let page = self.text_rows().saturating_sub(1).max(1);
        if !ctrl && (self.listing_key(k.code, page) || self.sound_key(&k)) {
            return;
        }
        if matches!(k.code, KeyCode::Esc | KeyCode::Char('x' | 'X')) && self.leave_member() {
            return;
        }
        let turn = match k.code {
            KeyCode::Char(']') => 1,
            KeyCode::Char('[') => -1,
            KeyCode::PageDown | KeyCode::Char(' ') | KeyCode::Right
                if !ctrl && self.picture_on() =>
            {
                1
            }
            KeyCode::PageUp | KeyCode::Char('b') | KeyCode::Left if !ctrl && self.picture_on() => {
                -1
            }
            _ => 0,
        };
        if turn != 0 && self.turn_page(turn) {
            return;
        }
        if ctrl {
            match k.code {
                KeyCode::Char('c') => {
                    self.quit = true;
                    self.quit_all = true;
                }
                KeyCode::Char('l') => self.full_redraw = true,
                KeyCode::Char('f') => self.scroll_down(page),
                KeyCode::Char('b') => self.scroll_up(page),
                KeyCode::Char('d') => self.scroll_down(page / 2),
                KeyCode::Char('u') => self.scroll_up(page / 2),
                KeyCode::Home => self.go_top(),
                KeyCode::End => self.go_end(),
                KeyCode::Left => self.view.hscroll = 0,
                KeyCode::Right => self.view.hscroll += 40,
                _ => {}
            }
            return;
        }
        match k.code {
            KeyCode::Esc | KeyCode::Char('x' | 'X') => self.quit = true,
            KeyCode::Char('q' | 'Q') => {
                self.quit = true;
                self.quit_all = true;
            }
            KeyCode::Char('o' | 'O') => self.open_external(),
            KeyCode::Char('B') => self.open_browser(),
            KeyCode::Up | KeyCode::Char('k') => self.scroll_up(1),
            KeyCode::Down | KeyCode::Enter | KeyCode::Char('j') => self.scroll_down(1),
            KeyCode::PageUp | KeyCode::Char('b') => self.scroll_up(page),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_down(page),
            KeyCode::Home | KeyCode::Char('g') => self.go_top(),
            KeyCode::End | KeyCode::Char('G') => self.go_end(),
            KeyCode::Left if self.view.table.is_some() && !self.view.hex => self.column_step(false),
            KeyCode::Right if self.view.table.is_some() && !self.view.hex => self.column_step(true),
            KeyCode::Left if !self.wrap() && !self.view.hex => {
                self.view.hscroll = self.view.hscroll.saturating_sub(if shift { 40 } else { 8 })
            }
            KeyCode::Right if !self.wrap() && !self.view.hex => {
                self.view.hscroll += if shift { 40 } else { 8 }
            }
            KeyCode::Char('f' | 'F' | '/') => self.prompt(PromptKind::Find(Dir::Forward)),
            KeyCode::Char('\\') => self.prompt(PromptKind::Find(Dir::Backward)),
            KeyCode::Char('a' | 'A' | 'n') => self.find(self.last_dir, true),
            KeyCode::Char('N') => self.find(
                match self.last_dir {
                    Dir::Forward => Dir::Backward,
                    Dir::Backward => Dir::Forward,
                },
                true,
            ),
            KeyCode::Char('l' | 'L' | ':') => self.prompt(PromptKind::Goto),
            KeyCode::Char('W') => self.open_web(),
            KeyCode::Char('w') if self.view.table.is_some() && !self.view.hex => {
                self.flash("Table view doesn't wrap: ←/→ move by column (D for text view)")
            }
            KeyCode::Char('d' | 'D') => self.toggle_table(),
            KeyCode::Char('s' | 'S') if self.view.table.is_some() && !self.view.hex => {
                let t = self.view.table.as_mut().expect("table view");
                t.colors = !t.colors;
                let on = t.colors;
                self.flash(if on {
                    "Column colors on"
                } else {
                    "Column colors off"
                });
            }
            KeyCode::Char('w') => {
                self.opts.wrap = !self.opts.wrap;
                self.view.top_sub = 0;
                self.view.hscroll = 0;
                self.normalize();
                self.flash(if self.opts.wrap {
                    "Wrap on"
                } else {
                    "Wrap off"
                });
            }
            KeyCode::Char('H') => self.toggle_hex(),
            KeyCode::Char('i' | 'I') => self.toggle_picture(),
            KeyCode::Char('&') => self.prompt(PromptKind::Filter),
            KeyCode::Char('>') => self.sort_by_column(false),
            KeyCode::Char('<') => self.sort_by_column(true),
            KeyCode::Char('p' | 'P') if self.view.table.is_some() && !self.view.hex => {
                let t = self.view.table.as_mut().expect("table view");
                t.pin = !t.pin;
                let on = t.pin;
                self.flash(if on {
                    "First column pinned"
                } else {
                    "First column scrolls"
                });
            }
            KeyCode::Char('p' | 'P') if !self.view.hex => self.toggle_reformat(),
            KeyCode::Char('y') => self.copy(false),
            KeyCode::Char('Y') => self.copy(true),
            KeyCode::Char('=') => self.mode = Mode::Info { scroll: 0 },
            KeyCode::Char('e' | 'E') => {
                self.opts.encoding = self.opts.encoding.next();
                self.invalidate_layout();
                self.normalize();
                self.flash(format!("Encoding: {}", self.opts.encoding.label()));
            }
            KeyCode::Char('#') => {
                self.opts.numbers = !self.opts.numbers;
                self.invalidate_layout();
                self.normalize();
            }
            KeyCode::Char('t' | 'T') => self.toggle_follow(),
            KeyCode::Char('c' | 'C') => {
                self.view.ansi = !self.view.ansi;
                self.invalidate_layout();
                self.normalize();
                self.flash(if self.view.ansi {
                    "ANSI colors on"
                } else {
                    "ANSI colors off: escapes shown raw"
                });
            }
            KeyCode::Char('s' | 'S') => {
                self.opts.highlight.enabled = !self.opts.highlight.enabled;
                let msg = match (&self.view.hl, self.opts.highlight.enabled) {
                    (_, false) => "Syntax highlighting off".to_string(),
                    (_, true) if self.view.ansi => {
                        "Syntax highlighting on, but this file's own ANSI colors are shown (C turns them off)".to_string()
                    }
                    (Some(h), true) => format!("Syntax highlighting on ({})", h.name()),
                    (None, true) => "Syntax highlighting on (no syntax recognized for this file)".to_string(),
                };
                self.flash(msg);
            }
            KeyCode::Char('r' | 'R') => {
                self.opts.regex = !self.opts.regex;
                self.flash(if self.opts.regex {
                    "Regex search"
                } else {
                    "Literal search"
                });
            }
            KeyCode::Char('m') => {
                self.mode = Mode::Mark { set: true };
                self.flash("Set mark: press a letter");
            }
            KeyCode::Char('\'') => {
                self.mode = Mode::Mark { set: false };
                self.flash("Jump to mark: press a letter");
            }
            KeyCode::Char('[') if self.cur > 0 => self.switch_file(self.cur - 1),
            KeyCode::Char(']') => self.switch_file(self.cur + 1),
            KeyCode::Char('[') => {}
            KeyCode::F(1) | KeyCode::Char('?' | 'h') => self.mode = Mode::Help { scroll: 0 },
            KeyCode::Char('K') => self.open_themes(),
            _ => {}
        }
    }

    /// Handles a mouse event; returns false if it was ignored (no redraw needed).
    pub fn on_mouse(&mut self, m: MouseEvent) -> bool {
        // Terminals differ in which modifier they pass through with the wheel,
        // so any of them turns vertical wheel motion sideways.
        let sideways = m
            .modifiers
            .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL);
        if let Mode::Help { scroll } | Mode::Info { scroll } = self.mode {
            let info = matches!(self.mode, Mode::Info { .. });
            let max = self.page_lines().len().saturating_sub(self.text_rows());
            let scroll = match m.kind {
                MouseEventKind::ScrollDown => (scroll + 3).min(max),
                MouseEventKind::ScrollUp => scroll.saturating_sub(3),
                MouseEventKind::Down(_) => {
                    self.mode = Mode::Normal;
                    return true;
                }
                _ => return false,
            };
            self.mode = if info {
                Mode::Info { scroll }
            } else {
                Mode::Help { scroll }
            };
            return true;
        }
        if let Mode::Themes(_) = self.mode {
            let Mode::Themes(mut p) = std::mem::replace(&mut self.mode, Mode::Normal) else {
                unreachable!()
            };
            let pick = p.mouse(m);
            let changed = pick != Pick::Stay;
            self.picked(pick, p);
            return changed;
        }
        if !matches!(self.mode, Mode::Normal) {
            return false;
        }
        match m.kind {
            MouseEventKind::ScrollDown if sideways => self.hscroll_by(8),
            MouseEventKind::ScrollUp if sideways => self.hscroll_by(-8),
            MouseEventKind::ScrollRight => self.hscroll_by(8),
            MouseEventKind::ScrollLeft => self.hscroll_by(-8),
            MouseEventKind::ScrollDown => self.scroll_down(3),
            MouseEventKind::ScrollUp => self.scroll_up(3),
            MouseEventKind::Down(MouseButton::Left) => {
                self.message = None;
                match self.button_at(m.column as usize, m.row as usize) {
                    Some(b) => self.press(b, m.modifiers.contains(KeyModifiers::SHIFT)),
                    None => self.click_row(m.row as usize),
                }
            }
            _ => return false,
        }
        true
    }

    /// A click on a listing's row selects it; a second click soon after opens it.
    fn click_row(&mut self, y: usize) {
        let Some((first, last)) = self.listing_rows() else {
            return;
        };
        // Row 0 is the status bar; a pinned header takes the first text row.
        let Some(y) = y.checked_sub(1 + usize::from(self.sticky_header().is_some())) else {
            return;
        };
        let line = self.view.top_line + y;
        if !(first..=last).contains(&line) {
            return;
        }
        let now = std::time::Instant::now();
        let double = self
            .last_click
            .is_some_and(|(t, l)| l == line && now.duration_since(t).as_millis() < 400);
        self.view.row = Some(line);
        self.last_click = Some((now, line));
        if double {
            self.last_click = None;
            self.open_entry();
        }
    }

    fn hscroll_by(&mut self, delta: isize) {
        if !self.wrap() && !self.view.hex {
            self.view.hscroll = self.view.hscroll.saturating_add_signed(delta);
        }
    }

    fn toggle_hex(&mut self) {
        if self.view.hex {
            self.view.hex = false;
            self.count_to(self.view.hex_top * 16);
            self.view.top_line = self.doc.line_of_offset(self.view.hex_top * 16);
            self.view.top_sub = 0;
        } else {
            self.view.hex_top = self.doc.line_start(self.view.top_line) / 16;
            self.view.hex = true;
        }
        self.invalidate_layout();
        self.normalize();
    }

    /// `P` outside a table: lays out JSON or XML, or shows a laid-out
    /// file as it is, near the same place. A filter or sort stays.
    fn toggle_reformat(&mut self) {
        let raw = self.view.derived.as_ref().map_or(&self.doc, |d| &d.base);
        let kind = match &raw.reformatted {
            Some(_) => None,
            None => match crate::reformat::kind(&raw.name, &raw.head(64 << 10)) {
                Some(k) => Some(k),
                None => return self.flash("P lays out JSON or XML; this doesn't look like either"),
            },
        };
        if raw.archive.is_some()
            || raw.table.is_some()
            || raw.converted.is_some()
            || raw.filter.is_some()
        {
            return self.flash(
                "P lays out JSON or XML that lyst reads itself, not a listing or converted text",
            );
        }
        if self.opts.follow {
            return self.error("Can't lay out a file being followed (T stops following)");
        }
        let ops = self.ops();
        if !ops.is_empty() {
            self.set_ops(Vec::new());
        }
        let top = self.view.top_line;
        self.count_lines(top + 2);
        let doc = std::mem::replace(&mut self.doc, Document::from_bytes("", Vec::new()));
        let (doc, line, msg) = match kind {
            None => {
                let mut doc = doc;
                let r = doc.reformatted.take().expect("reformatted");
                let at = r.src.get(top).copied().unwrap_or(0);
                (
                    *r.original,
                    Err(at),
                    format!("Showing the {} as it is (P lays it out)", r.kind.label()),
                )
            }
            Some(kind) => {
                let at = doc.line_start(top);
                let d = reformat_doc(doc, kind);
                match &d.reformatted {
                    Some(r) => {
                        let line = r.src.partition_point(|&o| o <= at).saturating_sub(1);
                        (
                            d,
                            Ok(line),
                            format!("{} laid out (P shows it as it is)", kind.label()),
                        )
                    }
                    None => (d, Ok(top), "Canceled".to_string()),
                }
            }
        };
        self.doc = doc;
        let mut view = View::new(&self.doc, &self.opts);
        view.ansi = self.view.ansi;
        view.hscroll = 0;
        self.view = view;
        self.view.top_line = match line {
            Ok(l) => l,
            Err(at) => {
                self.count_to(at);
                self.doc.line_of_offset(at)
            }
        };
        self.invalidate_layout();
        self.normalize();
        if !ops.is_empty() {
            self.set_ops(ops);
        }
        self.flash(msg);
        if self.doc.note.is_some() && self.doc.reformatted.is_some() {
            self.show_note();
        }
    }

    fn toggle_follow(&mut self) {
        if matches!(self.slots[self.cur].source, Source::Stdin) {
            return self.error("Can't follow standard input");
        }
        if self.doc.filter.is_some() || self.doc.converted.is_some() {
            return self.error("Can't follow preprocessed or converted input");
        }
        if self.doc.reformatted.is_some() {
            return self.error("Can't follow reformatted text (P shows the file as it is)");
        }
        if self.doc.compressed.is_some() {
            return self.error("Can't follow a compressed file");
        }
        if self.doc.archive.is_some() || !self.stack.is_empty() {
            return self.error("Can't follow an archive or a file inside one");
        }
        if self.view.derived.is_some() {
            return self
                .error("Can't follow while filtered or sorted (& then Enter shows all lines)");
        }
        self.opts.follow = !self.opts.follow;
        if self.opts.follow {
            self.tick();
            self.go_end();
            self.flash("Following file (T to stop)");
        } else {
            self.flash("Follow off");
        }
    }

    fn key_page(&mut self, k: KeyEvent, scroll: usize, info: bool) {
        let Some(scroll) = page_scroll(k.code, scroll, self.page_lines().len(), self.text_rows())
        else {
            return;
        };
        self.mode = if info {
            Mode::Info { scroll }
        } else {
            Mode::Help { scroll }
        };
    }

    fn key_mark(&mut self, k: KeyEvent, set: bool) {
        let KeyCode::Char(c) = k.code else { return };
        if !c.is_ascii_alphanumeric() {
            return;
        }
        if set {
            let off = self.top_offset();
            self.view.marks.insert(c, off);
            self.flash(format!("Mark '{c}' set"));
        } else if let Some(&off) = self.view.marks.get(&c) {
            self.jump_to_offset(off, 0);
            self.normalize();
        } else {
            self.error(format!("Mark '{c}' not set"));
        }
    }

    fn prompt(&mut self, kind: PromptKind) {
        self.mode = Mode::Prompt {
            kind,
            input: String::new(),
            hist: None,
        };
    }

    fn key_prompt(
        &mut self,
        k: KeyEvent,
        kind: PromptKind,
        mut input: String,
        mut hist: Option<usize>,
    ) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Char('c') if ctrl => return,
            KeyCode::Enter => return self.submit(kind, input),
            KeyCode::Char('u') if ctrl => input.clear(),
            KeyCode::Char('r') if ctrl => self.opts.regex = !self.opts.regex,
            KeyCode::Char(c) if !ctrl => input.push(c),
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Up
                if matches!(kind, PromptKind::Find(_) | PromptKind::Filter)
                    && !self.history.is_empty() =>
            {
                let i = hist.map_or(self.history.len() - 1, |i| i.saturating_sub(1));
                hist = Some(i);
                input = self.history[i].clone();
            }
            KeyCode::Down if hist.is_some() => {
                let i = hist.unwrap() + 1;
                if i < self.history.len() {
                    hist = Some(i);
                    input = self.history[i].clone();
                } else {
                    hist = None;
                    input.clear();
                }
            }
            _ => {}
        }
        self.mode = Mode::Prompt { kind, input, hist };
    }

    fn submit(&mut self, kind: PromptKind, input: String) {
        match kind {
            PromptKind::Goto if input.trim().is_empty() => {}
            PromptKind::Goto => self.goto(&input),
            PromptKind::Filter => self.apply_filter(&input),
            PromptKind::Find(dir) => {
                let pattern = if input.is_empty() {
                    match self.history.last() {
                        Some(p) => p.clone(),
                        None => return,
                    }
                } else {
                    input
                };
                match Search::new(&pattern, self.opts.regex) {
                    Ok(s) => {
                        self.history.retain(|h| *h != pattern);
                        self.history.push(pattern);
                        self.search = Some(s);
                        self.view.cur_match = None;
                        self.find(dir, false);
                    }
                    Err(e) => self.error(format!("Bad pattern: {e}")),
                }
            }
        }
    }

    // ---------------------------------------------------------------- drawing

    pub fn draw(&mut self, out: &mut impl Write) -> io::Result<()> {
        queue!(out, terminal::BeginSynchronizedUpdate, cursor::Hide)?;
        if self.full_redraw {
            crate::picture::hide(out)?;
            queue!(out, terminal::Clear(terminal::ClearType::All))?;
            crate::picture::screen_changed();
            self.full_redraw = false;
        }
        if let Some(text) = self.clipboard.take() {
            queue!(out, Print(crate::external::osc52(&text)))?;
        }
        self.draw_body(out)?;
        self.draw_themes(out)?;
        self.draw_status(out)?;
        self.draw_bottom(out)?;
        queue!(out, terminal::EndSynchronizedUpdate)?;
        out.flush()
    }

    /// The text area: the text, table, hex dump or help page.
    fn draw_body(&mut self, out: &mut impl Write) -> io::Result<()> {
        match self.mode {
            _ if self.picture_on()
                && !matches!(self.mode, Mode::Help { .. } | Mode::Info { .. }) =>
            {
                self.draw_picture(out)?
            }
            _ => {
                crate::picture::hide(out)?;
                self.draw_wave(out)?;
                self.draw_text_area(out)?;
            }
        }
        Ok(())
    }

    /// The text area, when no picture is shown.
    fn draw_text_area(&mut self, out: &mut impl Write) -> io::Result<()> {
        match self.mode {
            Mode::Help { scroll } | Mode::Info { scroll } => self.draw_page(out, scroll)?,
            _ if self.view.hex => self.draw_hex(out)?,
            _ if self.view.table.is_some() => {
                self.normalize();
                self.draw_table(out)?;
            }
            _ => {
                self.normalize();
                self.draw_text(out)?;
            }
        }
        Ok(())
    }

    fn row_matches(&self, hay: &[u8], base: usize) -> Vec<(usize, usize, bool)> {
        let Some(s) = &self.search else {
            return Vec::new();
        };
        s.matches_in(hay)
            .into_iter()
            .map(|(a, b)| (a, b, self.view.cur_match == Some((base + a, base + b))))
            .collect()
    }

    fn syntax_style(&self, spans: &[Span], byte: usize) -> Style {
        span_style(self.theme.text, spans, byte)
    }

    fn style_at(&self, matches: &[(usize, usize, bool)], byte: usize, base: Style) -> Style {
        match matches.iter().find(|&&(a, b, _)| byte >= a && byte < b) {
            Some(&(_, _, true)) => self.theme.current,
            Some(_) => self.theme.hit,
            None => base,
        }
    }

    fn draw_text(&mut self, out: &mut impl Write) -> io::Result<()> {
        let rows = self.text_rows();
        let gw = self.gutter_width();
        let tw = self.text_width();
        let hscroll = if self.wrap() { 0 } else { self.view.hscroll };
        let mut y = 0;
        let mut line = self.view.top_line;
        let mut bottom = line;
        while y < rows {
            if line >= self.doc.line_count() {
                let mut p = self.painter();
                // Past the end, as less marks it; a preview leaves it blank.
                if self.chrome {
                    p.text(self.theme.gutter, "~");
                }
                p.finish(out, self.row(y), self.theme.text)?;
                y += 1;
                continue;
            }
            let (start, text) = self.doc.line(line);
            let bytes: &[u8] = &text;
            let max = if self.wrap() {
                usize::MAX
            } else {
                hscroll + tw
            };
            let cells = self.layout(bytes, max);
            let matches = self.row_matches(bytes, start);
            let spans: Vec<Span> = match &mut self.view.hl {
                Some(h) if self.opts.highlight.enabled && !self.view.ansi => {
                    h.spans(&self.doc, line)
                }
                _ => Vec::new(),
            };
            let ranges = if self.wrap() {
                encoding::wrap_rows(&cells, tw)
            } else {
                vec![(0, cells.len())]
            };
            let skip = if line == self.view.top_line {
                self.view.top_sub
            } else {
                0
            };
            for (ri, &(a, b)) in ranges.iter().enumerate().skip(skip) {
                if y >= rows {
                    break;
                }
                let mut p = self.painter();
                if gw > 0 {
                    let g = if ri == 0 {
                        format!("{:>w$} ", self.orig_line(line) + 1, w = gw - 1)
                    } else {
                        " ".repeat(gw)
                    };
                    p.text(self.theme.gutter, &g);
                }
                let mut col = 0;
                for c in &cells[a..b] {
                    let w = c.width as usize;
                    let cstart = col;
                    col += w;
                    if col <= hscroll {
                        continue;
                    }
                    let base = if c.kind == CellKind::Special {
                        self.theme.special
                    } else {
                        apply_ansi(self.syntax_style(&spans, c.byte), &c.ansi)
                    };
                    let style = self.style_at(&matches, c.byte, base);
                    if cstart < hscroll {
                        p.text(style, &" ".repeat(col - hscroll));
                    } else if !p.put(style, c.ch, w) {
                        break;
                    }
                }
                p.finish(out, self.row(y), self.theme.text)?;
                y += 1;
            }
            bottom = line;
            line += 1;
        }
        self.view.bottom_line = bottom;
        Ok(())
    }

    fn draw_table(&mut self, out: &mut impl Write) -> io::Result<()> {
        let sticky = self.sticky_header();
        let Some(mut t) = self.view.table.take() else {
            return Ok(());
        };
        let rows = self.text_rows();
        let count = self.doc.line_count();
        let top = self.view.top_line;
        let body = rows - usize::from(sticky.is_some() && rows > 1);
        // Widen columns for everything about to be shown, so this frame lines up.
        {
            let lay = |b: &[u8], m| self.layout(b, m);
            for i in sticky.into_iter().chain(top..(top + body).min(count)) {
                let text = self.doc.line(i).1;
                let bytes: &[u8] = &text;
                if t.kind(i, bytes) != RowKind::Meta {
                    t.measure(bytes, &lay);
                }
            }
        }
        // The wheel may have scrolled the row cursor away: bring it along.
        if let Some(r) = self.view.row
            && !self.view.hex
        {
            let lo = top.max(t.header.map_or(0, |h| h + 1));
            let hi = (top + body).min(count).saturating_sub(1);
            if lo <= hi {
                self.view.row = Some(r.clamp(lo, hi));
            }
        }
        let mut y = 0;
        if let Some(h) = sticky.filter(|_| rows > 1) {
            self.draw_table_row(out, &t, h, y)?;
            y += 1;
        }
        let mut line = top;
        while y < rows {
            if line >= count {
                let mut p = self.painter();
                // Past the end, as less marks it; a preview leaves it blank.
                if self.chrome {
                    p.text(self.theme.gutter, "~");
                }
                p.finish(out, self.row(y), self.theme.text)?;
            } else {
                self.draw_table_row(out, &t, line, y)?;
                self.view.bottom_line = line;
                line += 1;
            }
            y += 1;
        }
        self.view.bottom_line = self
            .view
            .bottom_line
            .clamp(top, line.saturating_sub(1).max(top));
        self.view.table = Some(t);
        Ok(())
    }

    fn draw_table_row(
        &self,
        out: &mut impl Write,
        t: &Table,
        line: usize,
        y: usize,
    ) -> io::Result<()> {
        let gw = self.gutter_width();
        let hscroll = self.view.hscroll;
        let (start, text) = self.doc.line(line);
        let bytes: &[u8] = &text;
        let matches = self.row_matches(bytes, start);
        let kind = t.kind(line, bytes);
        let cells: Vec<TCell> = if kind == RowKind::Meta {
            let cells = self.layout(bytes, hscroll + self.text_width());
            cells
                .into_iter()
                .map(|cell| TCell { cell, col: None })
                .collect()
        } else {
            t.row_cells(bytes, &|b, m| self.layout(b, m))
        };
        let mut p = self.painter();
        if gw > 0 {
            p.text(
                self.theme.gutter,
                &format!("{:>w$} ", self.orig_line(line) + 1, w = gw - 1),
            );
        }
        let selected = self.view.row == Some(line) && kind == RowKind::Data;
        let fill = if selected {
            self.theme.select
        } else {
            self.theme.text
        };
        let style_of = |tc: &TCell| {
            if selected {
                return self.theme.select;
            }
            let c = &tc.cell;
            let base = match (kind, tc.col) {
                (RowKind::Meta, _) => self.theme.hint,
                _ if c.kind == CellKind::Special => self.theme.special,
                (_, None) => self.theme.gutter,
                // The cursor's column: highlighted in the header, or
                // underlined throughout when there's no header.
                (RowKind::Header, Some(k)) if k == t.cursor => Style {
                    bold: true,
                    ..self.theme.select
                },
                (_, Some(k)) => {
                    let mut s = self.theme.text;
                    if t.colors {
                        s.fg = self.theme.columns[k % self.theme.columns.len()];
                    }
                    if kind == RowKind::Header || (k == t.cursor && t.header.is_none()) {
                        s.bold = kind == RowKind::Header;
                        s.underline = true;
                    }
                    apply_ansi(s, &c.ansi)
                }
            };
            if tc.col.is_some() || kind == RowKind::Meta {
                self.style_at(&matches, c.byte, base)
            } else {
                base
            }
        };
        // A pinned first column (and its separator) stays at the left.
        let starts = t.column_starts();
        if kind != RowKind::Meta && t.pin && starts.len() > 2 && hscroll >= starts[1] {
            let mut col = 0;
            for tc in &cells {
                let w = tc.cell.width as usize;
                if col + w > starts[1] || !p.put(style_of(tc), tc.cell.ch, w) {
                    break;
                }
                col += w;
            }
            p.text(fill, &" ".repeat(starts[1].saturating_sub(col)));
        }
        let mut col = 0;
        for tc in &cells {
            let c = &tc.cell;
            let w = c.width as usize;
            let cstart = col;
            col += w;
            if col <= hscroll {
                continue;
            }
            let style = style_of(tc);
            if cstart < hscroll {
                p.text(style, &" ".repeat(col - hscroll));
            } else if !p.put(style, c.ch, w) {
                break;
            }
        }
        p.finish(out, self.row(y), fill)
    }

    fn draw_hex(&mut self, out: &mut impl Write) -> io::Result<()> {
        self.normalize();
        let len = self.doc.len();
        let digits = if len > 0xFFFF_FFFF { 12 } else { 8 };
        // Only the bytes on screen are read.
        let (vs, ve) = self.visible_range();
        let shown = self.doc.read(vs..ve);
        let matches = self.row_matches(&shown, vs);
        let enc = self.opts.encoding;
        for y in 0..self.text_rows() {
            let off = (self.view.hex_top + y) * 16;
            let mut p = self.painter();
            if off < len || (off == 0 && y == 0) {
                p.text(self.theme.gutter, &format!("{off:0digits$X}  "));
                let row = shown
                    .get(off - vs..(off + 16).min(ve) - vs)
                    .unwrap_or_default();
                for i in 0..16 {
                    let s = if i < row.len() {
                        self.style_at(&matches, off + i - vs, self.theme.text)
                    } else {
                        self.theme.text
                    };
                    let txt = row.get(i).map_or("  ".to_string(), |b| format!("{b:02x}"));
                    p.text(s, &txt);
                    p.text(self.theme.text, if i == 7 { "  " } else { " " });
                }
                p.text(self.theme.gutter, " │");
                for (i, &b) in row.iter().enumerate() {
                    let base = if hex_printable(b, enc) {
                        self.theme.text
                    } else {
                        self.theme.special
                    };
                    p.put(
                        self.style_at(&matches, off + i - vs, base),
                        encoding::hex_glyph(b, enc),
                        1,
                    );
                }
            }
            p.finish(out, self.row(y), self.theme.text)?;
        }
        Ok(())
    }

    fn draw_page(&self, out: &mut impl Write, scroll: usize) -> io::Result<()> {
        draw_page(
            out,
            &self.theme,
            self.width,
            &self.page_lines(),
            scroll,
            self.text_rows(),
        )
    }

    /// The theme picker, over the bottom of the text, while it's open.
    fn draw_themes(&mut self, out: &mut impl Write) -> io::Result<()> {
        let (rows, last) = (self.text_rows(), self.area_rows());
        let highlighted = self.view.hl.is_some()
            && !self.view.hex
            && self.view.table.is_none()
            && !self.view.ansi;
        let note = if highlighted {
            ""
        } else {
            "  (this view isn't highlighted)"
        };
        let (width, theme) = (self.width, &self.theme);
        let Mode::Themes(p) = &mut self.mode else {
            return Ok(());
        };
        let height = p.height(rows);
        // The text's last row is the one above the bottom bar.
        p.draw(out, last + 1 - height, height, width, theme, note)
    }

    fn draw_status(&self, out: &mut impl Write) -> io::Result<()> {
        let mut flags = vec![self.opts.encoding.label()];
        if self.view.hex {
            flags.push("HEX");
        } else if self.wrap() {
            flags.push("WRAP");
        }
        if self.opts.regex {
            flags.push("REGEX");
        }
        if let Some(t) = self.view.table.as_ref().filter(|_| !self.view.hex) {
            flags.insert(0, t.format.label);
        } else if let Some(h) = &self.view.hl
            && self.opts.highlight.enabled
            && !self.view.hex
            && !self.view.ansi
        {
            flags.insert(0, h.name());
        }
        if self.view.ansi && !self.view.hex {
            flags.push("ANSI");
        }
        if let Some(f) = &self.doc.filter {
            flags.insert(0, f);
        }
        if let Some(c) = &self.doc.converted {
            flags.insert(0, c.from);
        }
        if self.doc.reformatted.is_some() {
            flags.insert(0, "reformatted");
        }
        if let Some((codec, _)) = self.doc.compressed {
            flags.insert(0, codec.label());
        }
        if self.opts.follow {
            flags.push("FOLLOW");
        }
        let ops: Vec<String> = self
            .ops()
            .iter()
            .map(|o| match o {
                Op::Filter {
                    pattern, invert, ..
                } => format!("&{}{pattern}", if *invert { "!" } else { "" }),
                Op::Sort { col, desc } => {
                    format!("col {}{}", col + 1, if *desc { "↓" } else { "↑" })
                }
            })
            .collect();
        for o in ops.iter().rev() {
            flags.insert(0, o.as_str());
        }
        let right = if matches!(self.mode, Mode::Help { .. }) {
            "Help ".to_string()
        } else if matches!(self.mode, Mode::Info { .. }) {
            "File info ".to_string()
        } else if matches!(self.mode, Mode::Themes(_)) {
            "Themes ".to_string()
        } else if self.picture_on() {
            let (w, h) = self.view.image.as_ref().map_or((0, 0), |i| i.decoded.size);
            format!("Picture {w} × {h}  (I: details)  {} ", flags.join(" "))
        } else if self.view.hex {
            let (_, end) = self.visible_range();
            let pct = if self.doc.len() == 0 {
                100
            } else {
                end * 100 / self.doc.len()
            };
            format!(
                "Offset 0x{:X} of 0x{:X}  {pct:>3}%  {} ",
                self.view.hex_top * 16,
                self.doc.len(),
                flags.join(" ")
            )
        } else {
            let count = self.doc.line_count();
            let (pct, count) = if self.doc.indexed() {
                ((self.view.bottom_line + 1) * 100 / count, count.to_string())
            } else {
                // Still counting: how far through the bytes the screen is.
                let end = self
                    .doc
                    .line_end(self.view.bottom_line.max(self.view.top_line));
                (end * 100 / self.doc.len().max(1), format!("≥ {count}"))
            };
            let col = match &self.view.table {
                Some(t) => {
                    let name = t
                        .column_name(&self.doc, t.cursor)
                        .map_or(String::new(), |n| format!(" ({n})"));
                    format!(
                        "Column {}{name} of {}  ",
                        t.cursor + 1,
                        t.column_starts().len()
                    )
                }
                None if self.wrap() => String::new(),
                None => format!("Col {}  ", self.view.hscroll + 1),
            };
            format!(
                "Line {} of {count}  {col}{pct:>3}%  {} ",
                self.view.top_line + 1,
                flags.join(" ")
            )
        };
        let right = match (&self.playing, &self.view.wave, &self.mode) {
            (Some(p), Some(w), Mode::Normal | Mode::Prompt { .. } | Mode::Mark { .. }) => {
                let clock = crate::sound::clock;
                let state = if p.paused { "Paused" } else { "▶" };
                format!(
                    "{state} {} / {}  {right}",
                    clock(p.player.status().pos),
                    clock(w.duration())
                )
            }
            _ => right,
        };
        let mut left = format!(" {}", self.doc.name);
        if self.slots.len() > 1 {
            left.push_str(&format!("  [{}/{}]", self.cur + 1, self.slots.len()));
        }
        let rw = right.width();
        let avail = self.width.saturating_sub(rw + 1);
        if left.width() > avail {
            // Keep the end of long paths, which is the informative part.
            let chars: Vec<char> = left.chars().collect();
            let keep = avail.saturating_sub(2);
            left = format!(
                " …{}",
                chars[chars.len().saturating_sub(keep)..]
                    .iter()
                    .collect::<String>()
            );
        }
        let mut p = Painter::new(self.width);
        let s = Style {
            bold: true,
            ..self.theme.status
        };
        p.text(s, &left);
        let pad = self.width.saturating_sub(left.width() + rw);
        p.text(s, &" ".repeat(pad));
        p.text(self.theme.status, &right);
        p.finish(out, 0, self.theme.status)
    }

    fn draw_bottom(&self, out: &mut impl Write) -> io::Result<()> {
        let y = self.height.saturating_sub(1);
        let mut p = Painter::new(self.width);
        if let Mode::Prompt { kind, input, .. } = &self.mode {
            let label = match kind {
                PromptKind::Find(Dir::Forward) => "Find",
                PromptKind::Find(Dir::Backward) => "Find backward",
                PromptKind::Goto if self.view.hex => "Go to offset (dec, 0xHEX, N%)",
                PromptKind::Goto => "Go to line (N, N%, 0xOFFSET)",
                PromptKind::Filter => "Show lines matching (!pattern: not matching; empty: all)",
            };
            let regex = if self.opts.regex && matches!(kind, PromptKind::Find(_)) {
                " [regex]"
            } else {
                ""
            };
            return p.prompt(out, y, &self.theme, &format!("{label}{regex}: "), input, "");
        }
        match &self.message {
            Some((m, true)) => p.text(self.theme.error, m),
            Some((m, false)) => p.text(self.theme.text, m),
            None if matches!(self.mode, Mode::Help { .. } | Mode::Info { .. }) => {
                p.text(self.theme.hint, " Up/Down/PgUp/PgDn scroll · any other key returns")
            }
            None if matches!(self.mode, Mode::Themes(_)) => p.text(
                self.theme.hint,
                " Up/Down Preview  A-Z Jump to a name  Enter Keep  Esc Cancel",
            ),
            None if self.picture_on() && !self.stack.is_empty() => {
                p.text(self.theme.hint, " h Help  I Details  PgUp/PgDn or [ ] Previous/next  X Back to the list")
            }
            None if self.picture_on() => p.text(
                self.theme.hint,
                if self.slots.len() > 1 {
                    " h Help  I Details  [ ] Other files  O Open in an app  X Exit"
                } else {
                    " h Help  I Details  O Open in an app  X Exit"
                },
            ),
            None if self.sound_on() && self.playing.is_some() => {
                p.text(self.theme.hint, " h Help  Space Play/Pause  ←/→ 5 s (Shift: 30 s)  Home Start  Tab View  X Exit")
            }
            None if self.sound_on() && self.playable.is_ok() => {
                p.text(self.theme.hint, " h Help  Space Play  & Filter  < > Sort  D Text  O Open in an app  X Exit")
            }
            None if self.view.row.is_some() && !self.view.hex => p.text(
                self.theme.hint,
                if self.stack.is_empty() {
                    " h Help  Enter Open  F Find  & Filter  < > Sort  X Exit"
                } else {
                    " h Help  Enter Open  F Find  & Filter  < > Sort  X Back"
                },
            ),
            None if self.view.table.is_some() && !self.view.hex => p.text(
                self.theme.hint,
                if self.stack.is_empty() {
                    " h Help  & Filter  < > Sort  P Pin  S Colors  D Text  X Exit"
                } else {
                    " h Help  & Filter  < > Sort  P Pin  S Colors  D Text  X Back"
                },
            ),
            None => p.text(
                self.theme.hint,
                if self.from_browser || !self.stack.is_empty() {
                    " h Help  F Find  A Again  & Filter  L Line  w Wrap  H Hex  V Edit  X Back  Q Quit"
                } else {
                    " h Help  F Find  A Again  & Filter  L Line  w Wrap  H Hex  V Edit  B Browse  X Exit"
                },
            ),
        }
        p.finish(out, y, self.theme.text)
    }
}

fn apply_ansi(base: Style, a: &AnsiStyle) -> Style {
    if *a == AnsiStyle::default() {
        return base;
    }
    Style {
        fg: a.fg.unwrap_or(base.fg),
        bg: a.bg.unwrap_or(base.bg),
        bold: base.bold || a.bold,
        italic: base.italic || a.italic,
        underline: base.underline || a.underline,
        dim: base.dim || a.dim,
        reverse: base.reverse || a.reverse,
    }
}

/// The style of the highlighted text at `byte`, over plain text's `base`.
pub(crate) fn span_style(base: Style, spans: &[Span], byte: usize) -> Style {
    match highlight::span_at(spans, byte) {
        Some(s) => Style {
            fg: s.fg.unwrap_or(base.fg),
            bg: s.bg.unwrap_or(base.bg),
            bold: s.bold,
            italic: s.italic,
            underline: s.underline,
            ..base
        },
        None => base,
    }
}

fn hex_printable(b: u8, enc: Encoding) -> bool {
    match enc {
        Encoding::Cp437 => b != 0,
        Encoding::Ascii7 => (0x20..0x7f).contains(&(b & 0x7f)),
        _ => (0x20..0x7f).contains(&b),
    }
}

/// Accumulates one screen row of styled text, clipped to the screen width.
/// Where a key moves a help or info page of `len` lines shown in `rows`
/// rows, scrolled to `scroll`; `None` if it isn't a scrolling key.
pub(crate) fn page_scroll(code: KeyCode, scroll: usize, len: usize, rows: usize) -> Option<usize> {
    let page = rows.saturating_sub(1).max(1);
    let scroll = match code {
        KeyCode::Up | KeyCode::Char('k') => scroll.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => scroll + 1,
        KeyCode::PageUp | KeyCode::Char('b') => scroll.saturating_sub(page),
        KeyCode::PageDown | KeyCode::Char(' ') => scroll + page,
        _ => return None,
    };
    Some(scroll.min(len.saturating_sub(rows)))
}

/// Draws a help or info page from line `scroll` in the `rows` rows under
/// the status bar, with headings (lines starting with a capital) in bold.
pub(crate) fn draw_page(
    out: &mut impl Write,
    theme: &Theme,
    width: usize,
    lines: &[impl AsRef<str>],
    scroll: usize,
    rows: usize,
) -> io::Result<()> {
    for y in 0..rows {
        let mut p = Painter::new(width);
        if let Some(l) = lines.get(scroll + y).map(AsRef::as_ref) {
            let heading = l.chars().next().is_some_and(|c| c.is_ascii_uppercase());
            p.text(
                if heading {
                    Style {
                        bold: true,
                        ..theme.text
                    }
                } else {
                    theme.text
                },
                l,
            );
        }
        p.finish(out, y + 1, theme.text)?;
    }
    Ok(())
}

pub(crate) struct Painter {
    segs: Vec<(Style, String)>,
    col: usize,
    /// The screen column the row starts at.
    x: usize,
    width: usize,
}

impl Painter {
    pub fn new(width: usize) -> Self {
        Painter::new_at(0, width)
    }

    /// A row `width` columns wide starting at screen column `x`.
    pub fn new_at(x: usize, width: usize) -> Self {
        Painter {
            segs: Vec::new(),
            col: 0,
            x,
            width,
        }
    }

    /// Adds one character of display width `w`; false if it doesn't fit.
    pub fn put(&mut self, style: Style, ch: char, w: usize) -> bool {
        if self.col + w > self.width {
            return false;
        }
        match self.segs.last_mut() {
            Some((s, text)) if *s == style => text.push(ch),
            _ => self.segs.push((style, ch.to_string())),
        }
        self.col += w;
        true
    }

    pub fn text(&mut self, style: Style, s: &str) {
        for ch in s.chars() {
            let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if w > 0 && !self.put(style, ch, w) {
                break;
            }
        }
    }

    /// A prompt on line `y`: `label`, as much of the end of `input` as
    /// fits, then `hint`, with the cursor after the input.
    pub fn prompt(
        mut self,
        out: &mut impl Write,
        y: usize,
        theme: &Theme,
        label: &str,
        input: &str,
        hint: &str,
    ) -> io::Result<()> {
        let width = self.width;
        let shown = crate::browser::truncate_left(input, width.saturating_sub(label.width() + 1));
        self.text(
            Style {
                bold: true,
                ..theme.text
            },
            label,
        );
        self.text(theme.text, &shown);
        self.text(theme.hint, hint);
        let cx = self.x + (label.width() + shown.width()).min(width.saturating_sub(1));
        self.finish(out, y, theme.text)?;
        queue!(out, cursor::MoveTo(cx as u16, y as u16), cursor::Show)
    }

    pub fn finish(mut self, out: &mut impl Write, y: usize, fill: Style) -> io::Result<()> {
        let pad = self.width.saturating_sub(self.col);
        if pad > 0 {
            self.segs.push((fill, " ".repeat(pad)));
        }
        queue!(out, cursor::MoveTo(self.x as u16, y as u16))?;
        for (s, text) in &self.segs {
            queue!(out, SetAttribute(Attribute::Reset))?;
            for (on, attr) in [
                (s.bold, Attribute::Bold),
                (s.dim, Attribute::Dim),
                (s.italic, Attribute::Italic),
                (s.underline, Attribute::Underlined),
                (s.reverse, Attribute::Reverse),
            ] {
                if on {
                    queue!(out, SetAttribute(attr))?;
                }
            }
            queue!(
                out,
                SetForegroundColor(s.fg),
                SetBackgroundColor(s.bg),
                Print(text)
            )?;
        }
        queue!(out, SetAttribute(Attribute::Reset))
    }
}

/// Bytes read to recognize a file format; enough for every signature
/// `infer` knows.
const HEAD: usize = 8192;

/// A file's name for messages, or its whole path if it has no name.
fn file_label(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The MIME type recognized from a file's first bytes, with the usual
/// extension.
fn mime_type(head: &[u8]) -> String {
    match infer::get(head) {
        Some(t) => format!("{} (.{})", t.mime_type(), t.extension()),
        None => "not recognized from its contents".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The waveform's and the table's rows on an 80 × 24 screen, once the
    /// waveform is done.
    fn wave_screen(app: &mut App) -> vt100::Parser {
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.waiting() {
            assert!(std::time::Instant::now() < give_up, "still decoding");
            app.tick();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let mut out = Vec::new();
        app.draw(&mut out).unwrap();
        render(&out, 80, 24)
    }

    #[test]
    fn sounds_show_their_waveform_above_their_metadata() {
        let dir = std::env::temp_dir().join(format!("lyst-app-wave-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Half silence, half a square wave at full scale.
        let samples: Vec<i16> = (0..8000)
            .map(|i| {
                if i < 4000 {
                    0
                } else if i / 10 % 2 == 0 {
                    i16::MAX
                } else {
                    i16::MIN
                }
            })
            .collect();
        let path = dir.join("half.wav");
        std::fs::write(&path, crate::waveform::wav(&samples, 1)).unwrap();
        let other = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/people.csv");
        let sources = vec![Source::Path(path.clone()), Source::Path(other)];
        let doc = sources[0].load().unwrap();
        let mut app = App::new(sources, 0, doc, opts());
        app.resize(80, 24);
        app.truecolor = true;

        // 22 rows between the bars: 13 of waveform, a blank one, the table.
        let s = wave_screen(&mut app);
        let line = |s: &vt100::Parser, y: u16| s.screen().contents_between(y, 0, y, 80);
        assert_eq!(line(&s, 1).trim(), "▀".repeat(40));
        assert_eq!(
            s.screen().cell(1, 60).unwrap().fgcolor(),
            vt100::Color::Rgb(230, 60, 50)
        );
        assert!(line(&s, 1).starts_with(&" ".repeat(40)));
        // Silence is a line across the middle.
        assert!(line(&s, 7).starts_with(&"▀".repeat(40)), "{}", line(&s, 7));
        assert!(line(&s, 14).trim().is_empty());
        assert!(line(&s, 15).starts_with("Section"));
        assert_eq!(app.text_rows(), 8);

        // Filtering the table keeps it, and so does showing all again.
        assert!(app.set_ops(vec![Op::Sort {
            col: 1,
            desc: false
        }]));
        let s = wave_screen(&mut app);
        assert!(line(&s, 1).contains('▀') && line(&s, 15).starts_with("Section"));
        assert!(app.set_ops(Vec::new()));
        assert!(line(&wave_screen(&mut app), 1).contains('▀'));

        // Not over the hex dump, the help, or another file.
        app.on_key(KeyEvent::new(KeyCode::Char('H'), KeyModifiers::NONE));
        assert!(!line(&wave_screen(&mut app), 1).contains('▀') && app.text_rows() == 22);
        app.on_key(KeyEvent::new(KeyCode::Char('H'), KeyModifiers::NONE));
        app.on_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(!line(&wave_screen(&mut app), 1).contains('▀') && app.text_rows() == 22);
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.on_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
        assert!(!line(&wave_screen(&mut app), 1).contains('▀'));
        app.on_key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE));
        assert!(line(&wave_screen(&mut app), 1).contains('▀'));

        // A short window is all table.
        app.resize(80, 11);
        assert_eq!((app.wave_rows(), app.text_rows()), (0, 9));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A player that only writes down what it's told, and is where the test
    /// says it is.
    #[derive(Clone, Default)]
    struct FakePlayer {
        told: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        status: std::rc::Rc<std::cell::RefCell<crate::sound::Status>>,
        tap: Option<std::sync::Arc<crate::scope::Tap>>,
    }

    impl crate::sound::Player for FakePlayer {
        fn play(&mut self) {
            self.told.borrow_mut().push("play".into());
        }
        fn pause(&mut self) {
            self.told.borrow_mut().push("pause".into());
        }
        fn seek(&mut self, to: std::time::Duration) {
            self.told
                .borrow_mut()
                .push(format!("seek {}", to.as_secs()));
            self.status.borrow_mut().pos = to;
        }
        fn status(&self) -> crate::sound::Status {
            self.status.borrow().clone()
        }
        fn tap(&self) -> Option<std::sync::Arc<crate::scope::Tap>> {
            self.tap.clone()
        }
    }

    /// A viewer of a 100-second sound (and of a CSV file after it) that
    /// plays on a fake speaker, its waveform done.
    fn sound_app(tag: &str, check: crate::sound::Check) -> (App, FakePlayer) {
        let dir = std::env::temp_dir().join(format!("lyst-app-sound-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("long.wav");
        std::fs::write(&path, crate::waveform::wav(&vec![8000; 800_000], 1)).unwrap();
        let other = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/people.csv");
        let sources = vec![Source::Path(path), Source::Path(other)];
        let doc = sources[0].load().unwrap();
        let mut app = App::new(sources, 0, doc, opts());
        let fake = FakePlayer {
            tap: Some(crate::scope::Tap::new()),
            ..Default::default()
        };
        let f = fake.clone();
        app.speaker = crate::sound::Speaker::fake(check, move |_| Box::new(f.clone()));
        app.check_sound();
        app.mouse = true;
        app.truecolor = true;
        app.resize(80, 24);
        wave_screen(&mut app);
        let _ = std::fs::remove_dir_all(&dir);
        (app, fake)
    }

    fn sound_screen(app: &mut App) -> vt100::Parser {
        let mut out = Vec::new();
        app.draw(&mut out).unwrap();
        render(&out, 80, 24)
    }

    #[test]
    fn sounds_play_by_key() {
        let (mut app, fake) = sound_app("keys", Ok(()));
        let told = || std::mem::take(&mut *fake.told.borrow_mut());
        let press = |app: &mut App, code, m| app.on_key(KeyEvent::new(code, m));
        let none = KeyModifiers::NONE;
        // Not playing: the arrows select a column as usual.
        press(&mut app, KeyCode::Right, none);
        assert!(told().is_empty() && app.view.table.as_ref().unwrap().cursor == 1);

        press(&mut app, KeyCode::Char(' '), none);
        assert_eq!(told(), ["play"]);
        fake.status.borrow_mut().pos = std::time::Duration::from_secs(50);
        assert!(app.waiting() && app.tick(), "the playhead moved");
        let s = sound_screen(&mut app);
        assert!(
            s.screen()
                .contents_between(0, 0, 0, 80)
                .contains("▶ 0:50 / 1:40"),
            "{}",
            s.screen().contents()
        );
        // The playhead, halfway across the waveform, from top to bottom.
        for y in 1..=13 {
            assert_eq!(
                s.screen().cell(y, 40).unwrap().fgcolor(),
                vt100::Color::Rgb(240, 190, 60)
            );
        }
        assert!(!app.tick(), "nothing new to draw");

        press(&mut app, KeyCode::Right, none);
        press(&mut app, KeyCode::Left, KeyModifiers::SHIFT);
        press(&mut app, KeyCode::Left, KeyModifiers::SHIFT);
        press(&mut app, KeyCode::Home, none);
        assert_eq!(told(), ["seek 55", "seek 25", "seek 0", "seek 0"]);
        assert_eq!(app.view.table.as_ref().unwrap().cursor, 1);
        fake.status.borrow_mut().pos = std::time::Duration::from_secs(94);
        press(&mut app, KeyCode::Right, none);
        press(&mut app, KeyCode::Char(' '), none);
        assert_eq!(told(), ["seek 99", "pause"]);
        assert!(
            sound_screen(&mut app)
                .screen()
                .contents_between(0, 0, 0, 80)
                .contains("Paused 1:39 / 1:40")
        );
        // On past the end is the end.
        press(&mut app, KeyCode::Right, none);
        assert!(told().is_empty() && app.playing.is_none());
        press(&mut app, KeyCode::Char(' '), none);
        assert_eq!(told(), ["play"]);

        // It ends, and can be played again.
        fake.status.borrow_mut().ended = true;
        assert!(app.tick() && app.playing.is_none());
        *fake.status.borrow_mut() = Default::default();
        press(&mut app, KeyCode::Char(' '), none);
        assert_eq!(told(), ["play"]);
        // Leaving the file stops it.
        press(&mut app, KeyCode::Char(']'), none);
        assert!(app.playing.is_none());
        press(&mut app, KeyCode::Char('['), none);
        press(&mut app, KeyCode::Char(' '), none);
        fake.status.borrow_mut().error = Some("the device went away".into());
        assert!(app.tick() && app.playing.is_none());
        assert_eq!(
            app.message.as_ref().unwrap().0,
            "Can't play it: the device went away"
        );
    }

    #[test]
    fn sounds_play_by_button() {
        let (mut app, fake) = sound_app("buttons", Ok(()));
        let told = || std::mem::take(&mut *fake.told.borrow_mut());
        let click = |app: &mut App, column: u16, row: u16, modifiers| {
            app.on_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers,
            })
        };
        let none = KeyModifiers::NONE;
        let row = |app: &mut App| sound_screen(app).screen().contents_between(14, 0, 14, 80);
        let line = row(&mut app);
        assert_eq!(line.trim(), "[ « 5s ]  [  ▶ Play  ]  [ 5s » ]");
        let first = line.chars().position(|c| c == '[').unwrap() as u16;
        let (rewind, play, forward) = (first, first + 10, first + 24);

        // From the start, both ends of each button, and the gaps.
        click(&mut app, forward, 14, none);
        assert_eq!(told(), ["seek 5"]);
        assert!(app.playing.as_ref().unwrap().paused);
        click(&mut app, play, 14, none);
        assert_eq!(told(), ["play"]);
        assert_eq!(row(&mut app), line.replace(" ▶ Play ", "|| Pause"));
        click(&mut app, play + 11, 14, none);
        assert_eq!(told(), ["pause"]);
        click(&mut app, forward + 7, 14, KeyModifiers::SHIFT);
        click(&mut app, rewind + 7, 14, none);
        assert_eq!(told(), ["seek 35", "seek 30"]);
        for (x, y) in [
            (rewind - 1, 14),
            (rewind + 8, 14),
            (play + 12, 14),
            (forward + 8, 14),
            (play, 13),
            (play, 15),
        ] {
            click(&mut app, x, y, none);
        }
        assert!(told().is_empty());

        // With the mouse off they're gone, but not the waveform.
        app.mouse = false;
        assert!(row(&mut app).trim().is_empty());
        app.mouse = true;
        // A window too short for the waveform has them at the top.
        app.resize(80, 11);
        let mut out = Vec::new();
        app.draw(&mut out).unwrap();
        assert!(
            render(&out, 80, 11)
                .screen()
                .contents_between(1, 0, 1, 80)
                .contains("Play")
        );
        click(&mut app, play, 1, none);
        assert_eq!(told(), ["play"]);
        app.resize(30, 11);
        assert_eq!(app.wave_rows(), 0);
        // Not over the help.
        app.resize(80, 24);
        app.mode = Mode::Help { scroll: 0 };
        assert!(app.button_at(play as usize, 14).is_none());
    }

    #[test]
    fn tab_changes_the_view_of_a_sound_while_it_plays() {
        let (mut app, fake) = sound_app("views", Ok(()));
        let press = |app: &mut App, code| app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        press(&mut app, KeyCode::Tab);
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .0
                .contains("while the sound plays")
        );
        assert_eq!(app.opts.sound_view, SoundView::Waveform);

        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.message, Some(("Spectrogram".into(), false)));
        // A 1 kHz tone at full scale.
        let tap = fake.tap.clone().unwrap();
        let hear = |app: &mut App| {
            tap.set_rate(8000);
            app.tick();
            for i in 0..8000 {
                tap.push((std::f32::consts::FRAC_PI_4 * i as f32).sin());
                if i % 500 == 0 {
                    app.tick();
                }
            }
        };
        hear(&mut app);
        let row = |s: &vt100::Parser, y: u16| s.screen().contents_between(y, 0, y, 80);
        let s = sound_screen(&mut app);
        // 13 of the 22 rows, then the buttons, then the table.
        let tone = (1..=13)
            .find(|&y| row(&s, y).starts_with("  1k "))
            .expect("1k is labelled");
        assert_ne!(
            s.screen().cell(tone, 79).unwrap().fgcolor(),
            s.screen().cell(1, 79).unwrap().fgcolor()
        );
        assert!(
            row(&s, 14).contains("|| Pause"),
            "{}",
            s.screen().contents()
        );
        assert!(row(&s, 15).starts_with("Section"));
        assert_eq!(app.button_at(40, 14), Some(Button::Play));

        press(&mut app, KeyCode::Tab);
        hear(&mut app);
        let s = sound_screen(&mut app);
        assert!(
            row(&s, 1).starts_with("  0") && row(&s, 1).contains('█'),
            "{}",
            s.screen().contents()
        );
        assert!(row(&s, 13).contains("1k") && row(&s, 13).trim_end().ends_with("all"));
        // Back to the waveform when it ends; the choice stays.
        fake.status.borrow_mut().ended = true;
        app.tick();
        let s = sound_screen(&mut app);
        assert!(row(&s, 15).starts_with("Section") && app.opts.sound_view == SoundView::Analyzer);
        *fake.status.borrow_mut() = Default::default();
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.opts.sound_view, SoundView::Waveform);
    }

    #[test]
    fn sounds_that_can_not_play_say_why() {
        let (mut app, fake) = sound_app("barred", Err("this is an SSH session"));
        let s = sound_screen(&mut app);
        assert!(s.screen().contents_between(1, 0, 8, 80).contains('▀'));
        assert!(
            !s.screen().contents().contains("Play"),
            "{}",
            s.screen().contents()
        );
        app.on_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(app.message, Some(("this is an SSH session".into(), true)));
        assert!(app.playing.is_none() && fake.told.borrow().is_empty());
    }

    #[test]
    fn sounds_in_archives_and_damaged_ones() {
        let dir = std::env::temp_dir().join(format!("lyst-app-wave-tar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sounds.tar");
        let sound =
            std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/tone.flac"))
                .unwrap();
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(sound.len() as u64);
        h.set_cksum();
        tar.append_data(&mut h, "tone.flac", &sound[..]).unwrap();
        std::fs::write(&path, tar.into_inner().unwrap()).unwrap();
        let source = Source::Path(path);
        let doc = source.load().unwrap();
        let mut app = App::new(vec![source], 0, doc, opts());
        app.resize(80, 24);
        assert!(app.view.wave.is_none());
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.doc.name.ends_with("/tone.flac"), "{}", app.doc.name);
        assert!(
            wave_screen(&mut app)
                .screen()
                .contents_between(1, 0, 7, 80)
                .contains('▀')
        );

        // Metadata that reads but sound that doesn't: the table alone.
        let path = dir.join("cut.flac");
        std::fs::write(&path, &sound[..sound.len().min(4000) / 2]).unwrap();
        let source = Source::Path(path);
        if let Ok(doc) = source.load()
            && doc.table.is_some()
        {
            let mut app = App::new(vec![source], 0, doc, opts());
            app.resize(80, 24);
            let s = wave_screen(&mut app);
            let top = s.screen().contents_between(1, 0, 1, 80);
            assert_eq!(app.wave_rows() == 0, top.starts_with("Section"), "{top}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn images_open_as_a_picture_and_i_shows_their_metadata() {
        let photo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/photo.jpg");
        let source = Source::Path(photo.clone());
        let doc = source.load().unwrap();
        let mut app = App::new(vec![source], 0, doc, opts());
        app.resize(80, 24);
        app.truecolor = true;
        let screen = |app: &mut App| {
            let mut out = Vec::new();
            app.draw(&mut out).unwrap();
            render(&out, 80, 24)
        };
        let s = screen(&mut app);
        assert!(
            s.screen()
                .contents_between(0, 0, 0, 80)
                .contains("Picture 64 × 48  (I: details)")
        );
        // 64 × 48 pixels, as large as fits 22 rows: 59 × 44 pixels, centered.
        let picture_row = s.screen().contents_between(1, 0, 1, 80);
        assert_eq!(picture_row.trim(), "▀".repeat(59));
        assert!(matches!(
            s.screen().cell(1, 11).unwrap().fgcolor(),
            vt100::Color::Rgb(..)
        ));
        assert!(
            s.screen()
                .contents_between(23, 0, 23, 80)
                .contains("I Details")
        );

        app.on_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        let s = screen(&mut app);
        assert!(
            s.screen()
                .contents_between(1, 0, 1, 80)
                .starts_with("Section")
        );
        app.on_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert!(
            screen(&mut app)
                .screen()
                .contents_between(1, 0, 1, 80)
                .contains('▀')
        );

        // A file that isn't an image says what I is for.
        let source =
            Source::Path(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/people.csv"));
        let mut app = App::new(
            vec![source],
            0,
            Document::from_bytes("people.csv", b"a,b\n".to_vec()),
            opts(),
        );
        app.on_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        assert!(
            app.message
                .as_ref()
                .is_some_and(|(m, _)| m.starts_with("I shows the picture"))
        );

        // A preview doesn't decode it: the pane draws its own.
        let doc = Source::Path(photo).load().unwrap();
        let app = App::preview(doc, opts(), 0, 0, 40, 10);
        assert!(app.view.image.is_none());
    }

    #[test]
    fn a_preview_draws_only_in_its_area() {
        let text: String = (1..=20)
            .map(|i| format!("line {i} {}\n", "x".repeat(60)))
            .collect();
        let doc = Document::from_bytes("t.txt", text.into_bytes());
        let mut app = App::preview(doc, opts(), 40, 2, 30, 5);
        let mut out = Vec::new();
        app.draw_preview(&mut out).unwrap();
        let screen = render(&out, 80, 10);
        let s = screen.screen();
        for row in 0..10 {
            let line = s.contents_between(row, 0, row, 40);
            assert!(
                line.trim().is_empty(),
                "row {row} left of the area: {line:?}"
            );
            let right = s.contents_between(row, 70, row, 80);
            assert!(
                right.trim().is_empty(),
                "row {row} right of the area: {right:?}"
            );
        }
        // No status bar above, no bottom bar below: rows 2 to 6 hold lines 1 to 5.
        assert!(s.contents_between(1, 0, 1, 80).trim().is_empty());
        assert!(s.contents_between(7, 0, 7, 80).trim().is_empty());
        assert_eq!(s.contents_between(2, 40, 2, 47), "line 1 ");
        assert_eq!(s.contents_between(6, 40, 6, 47), "line 5 ");

        // Moved and resized, it lays the text out again.
        app.place(10, 0, 20, 3);
        let mut out = Vec::new();
        app.draw_preview(&mut out).unwrap();
        let s = render(&out, 80, 10);
        assert_eq!(
            s.screen().contents_between(0, 10, 0, 30),
            format!("line 1 {}", "x".repeat(13))
        );
        assert!(s.screen().contents_between(3, 0, 3, 80).trim().is_empty());
    }

    fn opts() -> Options {
        Options {
            wrap: false,
            hex: false,
            numbers: false,
            tab: 8,
            encoding: Encoding::Utf8,
            follow: false,
            classic: false,
            regex: false,
            highlight: HlConfig::new(false, None, None).unwrap(),
            ansi: true,
            sound_view: SoundView::Waveform,
            octave_bands: None,
        }
    }

    fn app(bytes: &[u8], opts: Options) -> App {
        let doc = Document::from_bytes("t", bytes.to_vec());
        let mut a = App::new(vec![Source::Stdin], 0, doc, opts);
        a.resize(80, 25);
        a
    }

    fn numbered(n: usize) -> Vec<u8> {
        (1..=n)
            .map(|i| format!("line {i}\n"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn v_asks_to_edit_and_warns_about_binary_files() {
        let mut a = app(b"piped\n", opts());
        a.on_key(key('v'));
        assert!(matches!(&a.message, Some((m, true)) if m.contains("Standard input")));
        assert!(a.want_edit.is_none());

        let dir = std::env::temp_dir().join(format!("lyst-app-edit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("notes.txt");
        let bin = dir.join("blob.bin");
        std::fs::write(&text, numbered(100)).unwrap();
        std::fs::write(&bin, b"\x7fELF\0\0\x01").unwrap();
        let open = |p: &std::path::Path| {
            let src = Source::Path(p.to_path_buf());
            let doc = src.load().unwrap();
            let mut a = App::new(vec![src], 0, doc, opts());
            a.resize(80, 25);
            a
        };

        let mut a = open(&text);
        a.goto_line(40);
        a.on_key(key('v'));
        assert_eq!(a.want_edit.take().as_deref(), Some(text.as_path()));
        // The "editor" changes the file; the viewer reloads it in place.
        std::fs::write(
            &text,
            format!(
                "new first line\n{}",
                String::from_utf8(numbered(100)).unwrap()
            ),
        )
        .unwrap();
        a.edited(Ok(std::process::ExitStatus::default()));
        assert_eq!(a.doc.line_count(), 101);
        assert_eq!(a.view.top_line, 39, "same line number");
        assert!(matches!(&a.message, Some((m, false)) if m.contains("Reloaded")));

        let mut a = open(&bin);
        a.on_key(key('v'));
        assert!(a.want_edit.is_none());
        assert!(
            matches!(&a.message, Some((m, true)) if m.contains("doesn't look like a text file"))
        );
        // Pressing it again edits anyway; any other key in between resets.
        a.on_key(key('V'));
        assert_eq!(a.want_edit.take().as_deref(), Some(bin.as_path()));
        a.on_key(key('v'));
        a.on_key(key('j'));
        a.on_key(key('v'));
        assert!(a.want_edit.is_none());

        // 'v' typed into a prompt is just text.
        let mut a = open(&text);
        a.on_key(key('f'));
        a.on_key(key('v'));
        assert!(a.want_edit.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn binary_files_open_in_hex_with_a_notice() {
        let a = app(b"\x7fELF\0\0\x01", opts());
        assert!(a.view.hex);
        assert!(matches!(&a.message, Some((m, false)) if m.contains("Binary")));
        let a = app(b"text\n", opts());
        assert!(!a.view.hex && a.message.is_none());
    }

    #[test]
    fn goto_line_is_one_based_and_clamped() {
        let mut a = app(&numbered(10), opts());
        a.goto_line(0);
        assert_eq!(a.view.top_line, 0);
        a.goto_line(3);
        assert_eq!(a.view.top_line, 2);
        a.goto_line(999);
        assert_eq!(a.view.top_line, 9);
    }

    #[test]
    fn large_documents_show_before_their_lines_are_counted() {
        let n = 3_000_000;
        let text = numbered(n);
        let big = || app(&text, opts());
        let mut a = big();
        assert!(!a.doc.indexed() && a.waiting());
        let s = screen(&mut a);
        assert!(
            s.iter().any(|r| r.contains("line 1 "))
                || s.iter().any(|r| r.trim_end().ends_with("line 1")),
            "{s:?}"
        );
        assert!(
            s.iter().any(|r| r.contains("Line 1 of ≥ ")),
            "the count so far: {s:?}"
        );

        // A line past those counted: counted to.
        a.goto_line(2_500_000);
        assert_eq!(a.view.top_line, 2_499_999);
        assert!(screen(&mut a).iter().any(|r| r.contains("line 2500000")));

        // A search hit past them.
        let mut a = big();
        a.set_search("line 2999990\n");
        let (start, _) = a.view.cur_match.unwrap();
        assert_eq!(a.doc.line_of_offset(start), 2_999_989);
        assert!(screen(&mut a).iter().any(|r| r.contains("line 2999990")));

        // Searching back from the first match wraps round to the last,
        // past the lines counted.
        let mut a = big();
        a.set_search("999999\n");
        assert_eq!(a.doc.line_of_offset(a.view.cur_match.unwrap().0), 999_998);
        assert!(!a.doc.indexed());
        screen(&mut a);
        a.find(Dir::Backward, true);
        assert_eq!(a.doc.line_of_offset(a.view.cur_match.unwrap().0), 2_999_998);
        assert!(screen(&mut a).iter().any(|r| r.contains("line 2999999")));

        // G counts them all.
        let mut a = big();
        a.on_key(key('G'));
        assert!(a.doc.indexed() && a.doc.line_count() == n);
        let s = screen(&mut a);
        assert!(
            s.iter().any(|r| r.contains("line 3000000"))
                && s.iter().any(|r| r.contains(&format!("of {n} "))),
            "{s:?}"
        );

        // So does a filter.
        let mut a = big();
        assert!(a.set_ops(vec![Op::filter("line 299999", false).unwrap()]));
        assert!(
            a.view
                .derived
                .as_ref()
                .is_some_and(|d| d.base.indexed() && d.map.len() == 11)
        );

        // Otherwise they're counted a piece at a time while idle.
        let mut a = big();
        while a.waiting() {
            assert!(a.tick(), "each piece redraws the status");
        }
        assert_eq!(a.doc.line_count(), n);
        assert!(!a.tick());
    }

    #[test]
    fn startup_search_finds_and_records_history() {
        let mut a = app(b"alpha\nbeta\ngamma\n", opts());
        a.set_search("gam");
        assert_eq!(a.view.cur_match, Some((11, 14)));
        assert_eq!(a.history, ["gam"]);
    }

    #[test]
    fn invalid_regex_reports_an_error() {
        let mut o = opts();
        o.regex = true;
        let mut a = app(b"x\n", o);
        a.set_search("(");
        assert!(a.search.is_none());
        assert!(matches!(a.message, Some((_, true))));
    }

    #[test]
    fn follow_mode_starts_at_the_end() {
        let mut o = opts();
        o.follow = true;
        let a = app(&numbered(1000), o);
        assert!(a.view.top_line > 900, "top_line = {}", a.view.top_line);
    }

    #[test]
    fn follow_survives_a_replacement_with_a_shorter_header() {
        let dir = std::env::temp_dir().join(format!("lyst-follow-vcf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("calls.vcf");
        let meta: String = (0..30).map(|i| format!("##meta{i}=x\n")).collect();
        std::fs::write(&path, format!("{meta}#CHROM\tPOS\nchr1\t1\n")).unwrap();
        let src = Source::Path(path.clone());
        let doc = src.load().unwrap();
        let mut o = opts();
        o.follow = true;
        let mut a = App::new(vec![src], 0, doc, o);
        a.resize(80, 25);
        assert_eq!(a.view.table.as_ref().and_then(|t| t.header), Some(30));

        // Replaced (as by rotation) with a valid file that has fewer metadata lines.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(
            &path,
            "##fileformat=VCFv4.2\n#CHROM\tPOS\nchr2\t2\nchr3\t3\n",
        )
        .unwrap();
        assert!(a.tick());
        assert_eq!(a.view.table.as_ref().and_then(|t| t.header), Some(1));
        a.draw(&mut Vec::new()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follow_waits_while_a_rotated_file_is_missing() {
        let dir = std::env::temp_dir().join(format!("lyst-follow-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        std::fs::write(&path, "old\n").unwrap();
        let src = Source::Path(path.clone());
        let doc = src.load().unwrap();
        let mut o = opts();
        o.follow = true;
        let mut a = App::new(vec![src], 0, doc, o);
        a.resize(80, 25);

        // Renamed away; the new file isn't there yet.
        std::fs::rename(&path, dir.join("app.log.1")).unwrap();
        assert!(a.tick(), "says so once");
        assert!(!a.tick(), "then waits quietly");
        assert!(a.opts.follow);
        assert_eq!(&*a.doc.line(0).1, b"old", "still showing what was there");

        std::fs::write(&path, "new\nlines\n").unwrap();
        assert!(a.tick());
        assert_eq!(
            (&*a.doc.line(0).1, &*a.doc.line(1).1),
            (&b"new"[..], &b"lines"[..])
        );
        assert!(matches!(&a.message, Some((m, false)) if m.contains("is back")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn file_information_and_editing_do_not_reopen_a_named_pipe() {
        let path = std::env::temp_dir().join(format!("lyst-info-fifo-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid C string naming a path; mkfifo only creates it.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        // Opening the pipe would wait for a writer that never comes.
        assert!(crate::external::file_head(&path, HEAD).is_err());
        // Nor does editing it (V), which checks for binary contents first.
        let mut a = App::new(
            vec![Source::Path(path.clone())],
            0,
            Document::from_bytes("fifo", b"x\n".to_vec()),
            opts(),
        );
        a.request_edit(None);
        assert!(a.want_edit.is_none());
        assert!(
            matches!(&a.message, Some((m, true)) if m.contains("not a regular file")),
            "{:?}",
            a.message
        );
        assert!(
            crate::external::file_head(Path::new("samples/project.zip"), HEAD)
                .is_ok_and(|h| h.starts_with(b"PK"))
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn repeated_shift_n_keeps_going_the_opposite_way() {
        let mut a = app(&numbered(100), opts());
        let press = |a: &mut App, c| {
            a.draw(&mut Vec::new()).unwrap();
            a.on_key(key(c));
            a.view.cur_match.unwrap()
        };
        a.set_search("line 5");
        let first = a.view.cur_match.unwrap();
        press(&mut a, 'n');
        let third = press(&mut a, 'n');
        let back = press(&mut a, 'N');
        assert!(back.0 < third.0, "N goes back");
        assert_eq!(
            press(&mut a, 'N'),
            first,
            "a second N goes further back, not forward again"
        );
        assert!(
            a.last_dir == Dir::Forward,
            "N doesn't change which way n goes"
        );
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn archive_app(path: &std::path::Path) -> App {
        let src = Source::Path(path.to_path_buf());
        let doc = src.load().unwrap();
        let mut a = App::new(vec![src], 0, doc, opts());
        a.resize(100, 20);
        a
    }

    #[test]
    fn a_comic_book_s_pages_show_as_pictures_and_turn() {
        for ext in ["cbr", "cbt"] {
            let path = crate::comic::tests::sample("turn", ext);
            let mut a = archive_app(&path);
            let index = a.archive_index().unwrap();
            let row = (0..a.doc.line_count())
                .find(|&r| index.entry_at(r).is_some_and(|e| e.name == "p1.jpg"))
                .unwrap();
            a.view.row = Some(row);
            a.on_key(code(KeyCode::Enter));
            assert!(
                a.picture_on() && a.doc.name.ends_with("/p1.jpg"),
                "{ext}: {}",
                a.doc.name
            );
            a.message = None;
            assert!(
                screen(&mut a)
                    .last()
                    .unwrap()
                    .contains("PgUp/PgDn or [ ] Previous/next")
            );
            // In reading order, not the archive's: p1, p2, p10.
            a.on_key(code(KeyCode::PageDown));
            assert!(
                a.picture_on() && a.doc.name.ends_with("/p2.jpg"),
                "{}",
                a.doc.name
            );
            a.on_key(key(' '));
            assert!(a.doc.name.ends_with("/p10.jpg"), "{}", a.doc.name);
            a.on_key(code(KeyCode::Right));
            assert!(a.doc.name.ends_with("/p10.jpg"));
            assert!(
                a.message
                    .as_ref()
                    .is_some_and(|(m, _)| m == "This is the last page")
            );
            a.on_key(code(KeyCode::PageUp));
            assert!(a.doc.name.ends_with("/p2.jpg"));
            // Its details instead of the picture: PgDn scrolls them, and
            // ] and [ still turn.
            a.on_key(key('I'));
            a.on_key(code(KeyCode::PageDown));
            assert!(a.doc.name.ends_with("/p2.jpg"));
            a.on_key(key(']'));
            assert!(a.doc.name.ends_with("/p10.jpg"), "{}", a.doc.name);
            a.on_key(key('['));
            assert!(a.doc.name.ends_with("/p2.jpg"), "{}", a.doc.name);
            a.on_key(key('x'));
            assert!(a.doc.archive.is_some() && !a.quit);
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn brackets_move_through_the_files_in_an_archive() {
        let mut a = archive_app(std::path::Path::new("samples/project.zip"));
        for _ in 0..3 {
            a.on_key(code(KeyCode::Down));
        }
        a.on_key(code(KeyCode::Enter));
        assert!(a.doc.name.ends_with("project/README.md"), "{}", a.doc.name);
        // The next file in the archive, past its directories; not the next
        // file named on the command line.
        a.on_key(key(']'));
        assert!(
            a.doc.name.ends_with("project/data/people.csv"),
            "{}",
            a.doc.name
        );
        a.on_key(key('['));
        assert!(a.doc.name.ends_with("project/README.md"), "{}", a.doc.name);
        a.on_key(key('['));
        assert!(a.doc.name.ends_with("project/README.md"));
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, _)| m == "This is the first file"),
            "{:?}",
            a.message
        );
        a.on_key(key('x'));
        assert!(a.doc.archive.is_some() && !a.quit);
    }

    #[test]
    fn rtf_documents_show_as_their_text() {
        let path = std::env::temp_dir().join(format!("lyst-rtf-{}.rtf", std::process::id()));
        let rtf = r"{\rtf1\ansi{\fonttbl{\f0 Times;}}{\info{\title Notes}{\author Ann}}\f0 First {\b line}\par Second\tab cell\par}";
        std::fs::write(&path, rtf).unwrap();
        let mut a = archive_app(&path);
        assert_eq!(&*a.doc.all(), b"First line\nSecond\tcell\n");
        assert_eq!(a.view_labels(), ["RTF"]);
        let info = a.info_lines().join("\n");
        assert!(
            info.contains("  Converted     from RTF to text by lyst (23 bytes of text)"),
            "{info}"
        );
        assert!(
            info.contains("  Title         Notes\n  Author        Ann"),
            "{info}"
        );
        a.on_key(key('T'));
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("converted")),
            "{:?}",
            a.message
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn minified_json_and_xml_are_laid_out_and_p_shows_them_as_they_are() {
        for (path, first, kind) in [
            ("samples/api.json", "  \"api\": \"v2\",", "JSON"),
            (
                "samples/feed.xml",
                "<feed xmlns=\"http://www.w3.org/2005/Atom\" xml:lang=\"en\">",
                "XML",
            ),
        ] {
            let src = Source::Path(path.into());
            let mut a = App::new(vec![src.clone()], 0, src.open().unwrap(), opts());
            a.resize(100, 20);
            assert!(a.doc.reformatted.is_some(), "{path}");
            assert_eq!(a.doc.line(1).1.as_ref(), first.as_bytes(), "{path}");
            assert!(a.view_labels().contains(&"reformatted"), "{path}");
            let info = a.info_lines().join("\n");
            assert!(
                info.contains(&format!("  Reformatted   {kind}, indented by lyst")),
                "{info}"
            );
            a.on_key(key('T'));
            assert!(
                a.message
                    .as_ref()
                    .is_some_and(|(m, _)| m.contains("reformatted")),
                "{:?}",
                a.message
            );
            a.on_key(key('P'));
            assert!(a.doc.reformatted.is_none());
            assert_eq!(a.doc.line_count(), 1, "{path}: as it is, one line");
            a.on_key(key('P'));
            assert!(a.doc.reformatted.is_some());
            // Shown raw (`cat`), it's as it is.
            assert_eq!(src.load().unwrap().line_count(), 1);
            // Highlighted as what it is, even with no name to go by (standard input).
            let piped = auto_reformat(Document::from_bytes(
                "<stdin>",
                std::fs::read(path).unwrap(),
            ));
            let hl = crate::highlight::DocHighlighter::detect(
                &piped,
                &HlConfig::new(true, None, None).unwrap(),
            );
            assert_eq!(
                hl.map(|h| h.name().to_string()).as_deref(),
                Some(kind),
                "{path}"
            );
        }
    }

    #[test]
    fn p_lays_out_json_lines_near_the_same_place_and_keeps_a_filter() {
        let path = std::env::temp_dir().join(format!("lyst-lines-{}.jsonl", std::process::id()));
        let text: String = (0..20)
            .map(|i| {
                format!(
                    "{{\"id\":{i},\"tag\":\"{}\"}}\n",
                    if i % 2 == 0 { "a" } else { "b" }
                )
            })
            .collect();
        std::fs::write(&path, text).unwrap();
        let mut a = archive_app(&path);
        a.resize(100, 6);
        assert!(a.doc.reformatted.is_none(), "short lines aren't minified");
        a.view.top_line = 3;
        a.on_key(key('P'));
        assert!(a.doc.reformatted.is_some());
        let line = |a: &App, i| String::from_utf8_lossy(&a.doc.line(i).1).into_owned();
        assert_eq!(line(&a, a.view.top_line), "{");
        assert_eq!(line(&a, a.view.top_line + 1), "  \"id\": 3,");
        a.on_key(key('P'));
        assert_eq!(a.view.top_line, 3, "back where it was");
        a.on_key(key('P'));
        a.apply_filter("\"a\"");
        assert_eq!(a.doc.line_count(), 10, "the laid-out tag lines");
        a.on_key(key('P'));
        assert!(
            a.view
                .derived
                .as_ref()
                .is_some_and(|d| d.base.reformatted.is_none())
        );
        assert_eq!(a.doc.line_count(), 10, "the even records, as they are");
        let _ = std::fs::remove_file(&path);
        // Not JSON or XML: a message, nothing else.
        let mut a = archive_app(std::path::Path::new("samples/peaks.rs"));
        a.on_key(key('P'));
        assert!(a.doc.reformatted.is_none());
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("doesn't look like")),
            "{:?}",
            a.message
        );
    }

    #[test]
    fn enter_opens_a_file_inside_an_archive_and_x_returns() {
        for path in [
            "samples/project.zip",
            "samples/project.tar",
            "samples/project.tar.gz",
        ] {
            let mut a = archive_app(std::path::Path::new(path));
            assert!(a.doc.archive.is_some(), "{path}");
            // Below the summary and the header: three directories, then README.md.
            assert_eq!(a.view.row, Some(2), "{path}");
            for _ in 0..3 {
                a.on_key(code(KeyCode::Down));
            }
            assert_eq!(a.view.row, Some(5));
            assert!(
                screen(&mut a)
                    .iter()
                    .any(|r| r.contains("project/README.md"))
            );
            a.on_key(code(KeyCode::Enter));
            assert_eq!(a.doc.name, format!("{path}/project/README.md"));
            assert!(a.doc.all().starts_with(b"# Sample files"), "{path}");
            assert!(
                a.current_path().is_none(),
                "no path to edit or open elsewhere"
            );
            a.on_key(key('o'));
            assert!(
                matches!(&a.message, Some((m, true)) if m.starts_with("A file inside an archive"))
            );
            a.on_key(key('x'));
            assert!(
                !a.quit && a.doc.archive.is_some() && a.view.row == Some(5),
                "{path}: back where it was"
            );

            // A directory doesn't open; a CSV opens as a table.
            a.on_key(code(KeyCode::Up));
            a.on_key(code(KeyCode::Enter));
            assert!(
                matches!(&a.message, Some((m, true)) if m.ends_with("is a directory")),
                "{:?}",
                a.message
            );
            a.on_key(code(KeyCode::Down));
            a.on_key(code(KeyCode::Down));
            a.on_key(code(KeyCode::Enter));
            assert!(
                a.doc.name.ends_with("project/data/people.csv") && a.view.table.is_some(),
                "{}",
                a.doc.name
            );
            a.on_key(code(KeyCode::Esc));
            assert!(a.doc.archive.is_some());
            a.on_key(key('x'));
            assert!(a.quit, "X in the listing itself exits as usual");
        }
    }

    #[test]
    fn data_files_open_as_tables_and_listings() {
        // A workbook lists its sheets; Enter shows one as a table.
        for path in ["samples/study.xlsx", "samples/study.ods"] {
            let mut a = archive_app(std::path::Path::new(path));
            assert!(a.doc.archive.is_some(), "{path}");
            assert!(
                screen(&mut a)
                    .iter()
                    .any(|r| r.contains("workbook: 2 sheets")),
                "{path}"
            );
            assert_eq!(a.view.row, Some(2));
            a.on_key(code(KeyCode::Enter));
            assert_eq!(a.doc.name, format!("{path}/Samples"));
            let t = a.view.table.as_ref().expect("a table");
            assert_eq!(t.column_starts().len(), 5, "{path}");
            assert!(
                matches!(&a.message, Some((m, false)) if m.contains("X returns to the workbook")),
                "{:?}",
                a.message
            );
            let rows = screen(&mut a);
            assert!(
                rows.iter()
                    .any(|r| r.contains("S1") && r.contains("2024-03-04") && r.contains("TRUE")),
                "{rows:#?}"
            );
            a.on_key(key('='));
            let info = a.info_lines().join("\n");
            assert!(
                info.contains("sheet “Samples”: 6 rows × 5 columns"),
                "{info}"
            );
            a.on_key(code(KeyCode::Esc));
            a.on_key(key('x'));
            assert!(
                a.doc.archive.is_some() && !a.quit,
                "{path}: back to the sheets"
            );
            a.on_key(code(KeyCode::Down));
            a.on_key(code(KeyCode::Enter));
            assert_eq!(a.doc.name, format!("{path}/Counts"));
        }

        // One table opens directly.
        let a = archive_app(std::path::Path::new("samples/samples.rds"));
        assert!(a.doc.archive.is_none() && a.view.table.is_some());
        assert!(
            a.info_lines()
                .iter()
                .any(|l| l.contains("R data.frame x: 6 rows × 5 columns"))
        );
        let a = archive_app(std::path::Path::new("samples/counts.npy"));
        assert_eq!(a.view.table.as_ref().unwrap().column_starts().len(), 6);
        assert!(
            a.current_path().is_some(),
            "still the file on disk, for O, V and Y"
        );

        // Arrays in an .npz, and an .npz in a zip.
        let mut a = archive_app(std::path::Path::new("samples/study.npz"));
        for _ in 0..4 {
            a.on_key(code(KeyCode::Down));
        }
        a.on_key(code(KeyCode::Enter));
        assert_eq!(a.doc.name, "samples/study.npz/replicates");
        assert!(
            a.doc
                .all()
                .starts_with(b"index\t0\t1\t2\t3\n0, 0\t0\t1\t2\t3\n")
        );
        let dir = std::env::temp_dir().join(format!("lyst-data-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let outer = dir.join("outer.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&outer).unwrap());
        z.start_file("study.xlsx", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut z, &std::fs::read("samples/study.xlsx").unwrap()).unwrap();
        z.finish().unwrap();
        let mut a = archive_app(&outer);
        a.on_key(code(KeyCode::Enter));
        assert!(
            a.doc
                .archive
                .as_ref()
                .is_some_and(|i| i.kind.noun() == "workbook"),
            "a workbook inside a zip is listed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_data_files_are_shown_as_they_are() {
        let dir = std::env::temp_dir().join(format!("lyst-bad-data-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("objects.npy");
        let mut b = b"\x93NUMPY\x01\x00\x46\x00".to_vec();
        b.extend(
            format!(
                "{:<69}\n",
                "{'descr': '|O', 'fortran_order': False, 'shape': (1,), }"
            )
            .as_bytes(),
        );
        b.extend([0x80, 0x04, 0x95]);
        std::fs::write(&p, &b).unwrap();
        let a = archive_app(&p);
        assert!(a.view.hex && a.view.table.is_none());
        assert!(
            matches!(&a.message, Some((m, true)) if m.contains("can't show NumPy arrays of type |O")),
            "{:?}",
            a.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A sample file as stored in the sample archives: with LF line endings,
    /// though a Windows checkout may have given the file itself CRLF.
    fn sample(name: &str) -> Vec<u8> {
        std::fs::read(format!("samples/{name}"))
            .unwrap()
            .into_iter()
            .filter(|&b| b != b'\r')
            .collect()
    }

    #[test]
    fn links_filters_and_archives_inside_archives() {
        // The tar's last entry is a symlink: it opens what it points to.
        let mut a = archive_app(std::path::Path::new("samples/project.tar"));
        a.on_key(code(KeyCode::End));
        a.on_key(code(KeyCode::Enter));
        assert_eq!(&*a.doc.all(), &sample("variants.vcf")[..]);
        a.on_key(key('x'));

        // Filtered to one row, Enter opens that entry of the original.
        a.on_key(key('&'));
        for c in "scores".chars() {
            a.on_key(key(c));
        }
        a.on_key(code(KeyCode::Enter));
        a.on_key(code(KeyCode::Enter));
        assert!(
            a.doc.name.ends_with("project/data/scores.tsv"),
            "{}",
            a.doc.name
        );
        assert_eq!(&*a.doc.all(), &sample("scores.tsv")[..]);

        // A tar.gz stored in a zip: a listing within a listing.
        let dir = std::env::temp_dir().join(format!("lyst-nested-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let outer = dir.join("outer.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&outer).unwrap());
        z.start_file("inner.tar.gz", zip::write::SimpleFileOptions::default())
            .unwrap();
        io::Write::write_all(&mut z, &std::fs::read("samples/project.tar.gz").unwrap()).unwrap();
        z.finish().unwrap();
        let mut a = archive_app(&outer);
        a.on_key(code(KeyCode::Enter));
        assert!(a.doc.archive.is_some(), "the inner archive is listed");
        assert_eq!(a.doc.name, format!("{}/inner.tar.gz", outer.display()));
        for _ in 0..3 {
            a.on_key(code(KeyCode::Down));
        }
        a.on_key(code(KeyCode::Enter));
        assert!(
            a.doc
                .name
                .ends_with("outer.zip/inner.tar.gz/project/README.md"),
            "{}",
            a.doc.name
        );
        a.on_key(key('x'));
        a.on_key(key('x'));
        assert!(a.doc.name.ends_with("outer.zip") && !a.quit);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_externally_needs_a_real_file() {
        let mut a = app(b"piped\n", opts());
        a.on_key(key('o'));
        assert!(matches!(&a.message, Some((m, true)) if m.contains("Standard input")));
        assert!(!a.quit);
    }

    #[test]
    fn capital_b_opens_the_browser() {
        let mut a = app(b"x\n", opts());
        a.on_key(key('B'));
        assert!(a.quit && !a.quit_all);
        assert!(a.want_browser.is_some());
        // Lowercase b still pages up.
        let mut a = app(b"x\n", opts());
        a.on_key(key('b'));
        assert!(!a.quit && a.want_browser.is_none());
    }

    /// Draws a frame and returns the screen as text, one string per row.
    #[test]
    fn bgzip_files_are_read_a_block_at_a_time() {
        let dir = std::env::temp_dir().join(format!("lyst-app-bgzf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text: Vec<u8> = (0..5000)
            .flat_map(|i| format!("chr1\t{i}\tA\tG\n").into_bytes())
            .collect();
        let gz = dir.join("calls.vcf.gz");
        std::fs::write(&gz, crate::bgzf::tests::bgzip(&text, 4096)).unwrap();
        let src = Source::Path(gz.clone());
        let doc = src.load().unwrap();
        assert!(doc.bgzf().is_some(), "read lazily");
        assert_eq!(
            doc.compressed.map(|c| c.0),
            Some(crate::compress::Codec::Bgzf)
        );
        assert_eq!(
            (doc.line_count(), &*doc.line(4999).1),
            (5000, &b"chr1\t4999\tA\tG"[..])
        );
        let mut a = App::new(vec![src], 0, doc, opts());
        a.resize(80, 25);
        let info = a.info_lines().join("\n");
        let blocks = text.len().div_ceil(4096);
        assert!(
            info.contains(&format!("bgzip, {blocks} blocks, ")),
            "{info}"
        );
        a.on_key(key('t'));
        assert!(!a.opts.follow, "compressed files aren't followed");

        // An archive inside bgzip is still listed, from the whole
        // decompressed bytes.
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_ustar();
        h.set_size(text.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, "calls.vcf", &text[..]).unwrap();
        let tgz = dir.join("calls.tar.gz");
        std::fs::write(
            &tgz,
            crate::bgzf::tests::bgzip(&tar.into_inner().unwrap(), 0xff00),
        )
        .unwrap();
        let doc = Source::Path(tgz).load().unwrap();
        assert!(doc.archive.is_some() && doc.bgzf().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_filter_unsorts_rows_too_many_to_sort() {
        let text: String = (0..300).map(|i| format!("r{i},{}\n", 300 - i)).collect();
        let doc = Document::from_bytes("t.csv", format!("name,n\n{text}").into_bytes());
        let mut a = App::new(vec![Source::Stdin], 0, doc, opts());
        a.row_limits = rows::Limits {
            kept: 1 << 20,
            sorted: 100,
        };
        a.resize(80, 25);
        a.apply_filter("r5");
        assert!(a.view.derived.is_some());
        a.view.table.as_mut().unwrap().cursor = 1;
        a.sort_by_column(false);
        assert!(
            a.ops().iter().any(|o| !o.is_filter()),
            "the filtered rows are few enough"
        );
        a.apply_filter("");
        assert!(a.view.derived.is_none(), "all lines, unsorted");
        assert!(
            matches!(&a.message, Some((m, false)) if m.contains("too many to sort")),
            "{:?}",
            a.message
        );
        // A sort past the limit is refused.
        a.sort_by_column(false);
        assert!(
            matches!(&a.message, Some((m, true)) if m.contains("& filters them first")),
            "{:?}",
            a.message
        );
    }

    fn screen(a: &mut App) -> Vec<String> {
        let mut out = Vec::new();
        a.draw(&mut out).unwrap();
        let s = String::from_utf8(out).unwrap();
        let mut rows = vec![String::new(); a.height];
        let mut y = 0;
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\x1b' {
                if let Some(r) = rows.get_mut(y) {
                    r.push(c);
                }
                continue;
            }
            // CSI: parameters, then a final letter. MoveTo is `row;colH`, 1-based.
            if chars.next_if_eq(&'[').is_some() {
                let mut params = String::new();
                while let Some(&p) = chars.peek() {
                    chars.next();
                    if p.is_ascii_alphabetic() {
                        if p == 'H' {
                            let mut at = params.split(';').map(|n| n.parse::<usize>().unwrap_or(1));
                            y = at.next().unwrap_or(1) - 1;
                            // Rows are drawn whole from column 1, so drawing
                            // one again (as the theme picker does) replaces it.
                            if at.next().unwrap_or(1) == 1
                                && let Some(r) = rows.get_mut(y)
                            {
                                r.clear();
                            }
                        }
                        break;
                    }
                    params.push(p);
                }
            }
        }
        rows.iter().map(|r| r.trim_end().to_string()).collect()
    }

    fn named(name: &str, bytes: &[u8]) -> App {
        let mut a = App::new(
            vec![Source::Stdin],
            0,
            Document::from_bytes(name, bytes.to_vec()),
            opts(),
        );
        a.resize(60, 8);
        a
    }

    #[test]
    fn csv_files_open_as_aligned_tables() {
        let mut a = named(
            "people.csv",
            b"name,age,city\nann,3,\"Paris, FR\"\nbartholomew,41,Oslo\n",
        );
        let s = screen(&mut a);
        assert_eq!(s[1], "name        │ age │ city");
        assert_eq!(s[2], "ann         │ 3   │ Paris, FR");
        assert_eq!(s[3], "bartholomew │ 41  │ Oslo");
        assert!(s[0].contains("CSV"), "status: {}", s[0]);
        assert!(s[7].contains("D Text"), "bottom: {}", s[7]);
    }

    #[test]
    fn vcf_metadata_is_plain_and_header_sticks_when_scrolled() {
        let mut v = b"##fileformat=VCFv4.2\n##source=test\n#CHROM\tPOS\tREF\n".to_vec();
        for i in 1..=20 {
            v.extend(format!("chr1\t{}\tA\n", i * 100).bytes());
        }
        let mut a = named("calls.vcf", &v);
        let s = screen(&mut a);
        assert_eq!(s[1], "##fileformat=VCFv4.2");
        assert_eq!(s[3], "#CHROM │ POS  │ REF");
        a.goto_line(10);
        let s = screen(&mut a);
        assert_eq!(s[1], "#CHROM │ POS  │ REF", "header pinned");
        assert_eq!(s[2], "chr1   │ 700  │ A");
        // At the end, the last row is still visible below the pinned header.
        a.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        let s = screen(&mut a);
        assert_eq!(s[6], "chr1   │ 2000 │ A");
    }

    #[test]
    fn preformatted_preprocessor_output_is_left_alone() {
        let csvlook = b"| name | age |\n| ---- | --- |\n| Ann  |  34 |\n| Dana, Jr |  52 |\n";
        let doc = Document::from_bytes("people.csv.gz", csvlook.to_vec())
            .filtered(Some("lesspipe.sh".into()));
        let a = App::new(vec![Source::Stdin], 0, doc, opts());
        assert!(a.view.table.is_none());
        // Plain decompressed CSV still gets the table view.
        let doc = Document::from_bytes("people.csv.gz", b"name,age\nAnn,34\n".to_vec())
            .filtered(Some("lesspipe.sh".into()));
        let a = App::new(vec![Source::Stdin], 0, doc, opts());
        assert_eq!(a.view.table.as_ref().map(|t| t.format.label), Some("CSV"));
    }

    #[test]
    fn d_toggles_table_view_and_sniffs_unknown_files() {
        let mut a = named("<stdin>", b"a\tb\n1\t2\n");
        assert!(a.view.table.is_none());
        a.on_key(key('d'));
        assert_eq!(a.view.table.as_ref().map(|t| t.format.label), Some("TSV"));
        assert_eq!(screen(&mut a)[1], "a │ b");
        a.on_key(key('D'));
        assert!(a.view.table.is_none());
        assert_eq!(screen(&mut a)[1], "a       b", "back to tab-expanded text");

        let mut a = named("notes.txt", b"no separators here\n");
        a.on_key(key('d'));
        assert!(a.view.table.is_none());
        assert!(matches!(&a.message, Some((m, true)) if m.contains("No columns")));
    }

    #[test]
    fn arrows_move_the_column_cursor_and_scroll_only_when_needed() {
        let mut a = named(
            "w.tsv",
            b"aaaaaaaaaa\tbbbbbbbbbb\tcccccccccc\tdddddddddd\tneedle\n",
        );
        assert!(
            screen(&mut a)[0].contains("Column 1 (aaaaaaaaaa) of 5"),
            "{}",
            screen(&mut a)[0]
        );
        // Columns start at 0, 13, 26, 39 and 52; 30 columns fit on screen.
        a.resize(30, 8);
        let right = KeyEvent::new(KeyCode::Right, KeyModifiers::NONE);
        let left = KeyEvent::new(KeyCode::Left, KeyModifiers::NONE);
        // Column 2 is already on screen: the cursor moves, nothing scrolls.
        a.on_key(right);
        assert_eq!((a.current_column(), a.view.hscroll), (Some(1), 0));
        // Column 3 isn't: scroll just enough, keeping the pinned first column.
        a.on_key(right);
        assert_eq!(a.view.hscroll, 26);
        assert!(
            screen(&mut a)[1].starts_with("aaaaaaaaaa │ cccccccccc"),
            "{:?}",
            screen(&mut a)
        );
        a.on_key(right);
        assert_eq!(a.view.hscroll, 39);
        a.on_key(right);
        a.on_key(right);
        assert_eq!(a.current_column(), Some(4), "stops at the last column");
        // Going back scrolls only once the column is off screen.
        a.on_key(left);
        assert_eq!(a.view.hscroll, 39);
        a.on_key(left);
        assert_eq!(a.view.hscroll, 26);
        a.on_key(left);
        assert_eq!(
            a.view.hscroll, 0,
            "column 2 sits right after the pinned one"
        );
        a.on_key(left);
        a.on_key(left);
        assert_eq!((a.current_column(), a.view.hscroll), (Some(0), 0));
        // Unpinned, column 3 needs less scrolling.
        a.on_key(key('p'));
        a.on_key(right);
        a.on_key(right);
        assert_eq!(a.view.hscroll, 13);
        assert!(screen(&mut a)[1].starts_with("bbbbbbbbbb │"));
        // A search hit moves the cursor to its column.
        a.set_search("needle");
        assert_eq!(a.current_column(), Some(4));
        assert!(screen(&mut a)[1].contains("needle"));
    }

    #[test]
    fn s_toggles_column_colors_and_w_is_refused_in_table_view() {
        let mut a = named("x.csv", b"a,b\n");
        a.on_key(key('s'));
        assert!(!a.view.table.as_ref().unwrap().colors);
        assert!(
            a.opts.highlight.enabled == opts().highlight.enabled,
            "syntax setting untouched"
        );
        a.on_key(key('w'));
        assert!(!a.opts.wrap);
        assert!(matches!(&a.message, Some((m, false)) if m.contains("doesn't wrap")));
    }

    fn typed(a: &mut App, s: &str) {
        for c in s.chars() {
            a.on_key(key(c));
        }
    }

    fn enter(a: &mut App) {
        a.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    #[test]
    fn ampersand_filters_lines_and_keeps_line_numbers() {
        let mut o = opts();
        o.numbers = true;
        let mut a = app(b"alpha 1\nbeta 2\nalpha 3\ngamma 4\n", o);
        a.resize(40, 8);
        typed(&mut a, "&alpha");
        enter(&mut a);
        let s = screen(&mut a);
        assert_eq!(&s[1..4], ["1 alpha 1", "3 alpha 3", "~"], "{s:?}");
        assert!(s[0].contains("&alpha"), "status shows the filter: {}", s[0]);
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("Showing 2 of 4 lines")),
            "{:?}",
            a.message
        );
        // L goes by the file's line numbers (on a screen small enough to scroll).
        a.resize(40, 3);
        typed(&mut a, "L3");
        enter(&mut a);
        assert_eq!(a.orig_line(a.view.top_line), 2);
        a.resize(40, 8);

        // Inverted.
        typed(&mut a, "&!alpha");
        enter(&mut a);
        assert_eq!(&screen(&mut a)[1..3], ["2 beta 2", "4 gamma 4"]);
        // No match changes nothing.
        typed(&mut a, "&zzz");
        enter(&mut a);
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, err)| *err && m.contains("No lines match"))
        );
        assert_eq!(screen(&mut a)[1], "2 beta 2");
        // & then Enter shows everything, back near the same place.
        a.resize(40, 3);
        typed(&mut a, "&");
        enter(&mut a);
        assert!(a.view.derived.is_none());
        assert_eq!(a.doc.line_count(), 4);
        assert_eq!(a.view.top_line, 1, "beta was at the top");
        assert!(!screen(&mut a)[0].contains('&'));
    }

    #[test]
    fn table_sorts_by_the_cursor_column() {
        let csv = b"name,city,score\nann,Oslo,10\nbob,Paris,9\ncy,Lima,100\n";
        let mut a = named("t.csv", csv);
        a.resize(80, 8);
        let right = KeyEvent::new(KeyCode::Right, KeyModifiers::NONE);
        // Column 2 (city): text.
        a.on_key(right);
        a.on_key(key('>'));
        let s = screen(&mut a);
        assert!(
            s[2].starts_with("cy") && s[3].starts_with("ann") && s[4].starts_with("bob"),
            "{s:?}"
        );
        assert!(s[0].contains("Column 2 (city) of 3"), "status: {}", s[0]);
        // Column 3 (score): numbers by value.
        a.on_key(right);
        a.on_key(key('>'));
        let s = screen(&mut a);
        assert!(
            s[1].starts_with("name") && s[2].starts_with("bob") && s[4].starts_with("cy"),
            "{s:?}"
        );
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("column 3 (score)")),
            "{:?}",
            a.message
        );
        a.on_key(key('<'));
        assert!(screen(&mut a)[2].starts_with("cy"), "{:?}", screen(&mut a));
        assert_eq!(a.current_column(), Some(2), "the cursor survives sorting");
        // The same key again restores file order.
        a.on_key(key('<'));
        assert!(a.view.derived.is_none());
        assert!(screen(&mut a)[2].starts_with("ann"));
        // The pinned first column can be sorted too.
        a.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        a.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        a.on_key(key('<'));
        assert!(screen(&mut a)[2].starts_with("cy"), "{:?}", screen(&mut a));
        // Sorting needs table view.
        let mut a = app(b"x\n", opts());
        a.on_key(key('>'));
        assert!(a.message.as_ref().is_some_and(|(_, err)| *err));
    }

    #[test]
    fn y_copies_with_osc52() {
        let mut a = app(b"first\nsecond line\n", opts());
        a.on_key(key('y'));
        let mut out = Vec::new();
        a.draw(&mut out).unwrap();
        let out = String::from_utf8_lossy(&out);
        assert!(out.contains("\x1b]52;c;Zmlyc3Q=\x07"), "{out:?}");
        // Only sent once.
        let mut again = Vec::new();
        a.draw(&mut again).unwrap();
        assert!(!String::from_utf8_lossy(&again).contains("]52;"));
        // The line with the current match wins.
        typed(&mut a, "/second");
        enter(&mut a);
        a.on_key(key('y'));
        assert_eq!(a.clipboard.as_deref(), Some("second line"));
        a.on_key(key('Y'));
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, err)| *err && m.contains("Standard input"))
        );
    }

    #[test]
    fn info_help_and_hex_keys() {
        let mut a = named("t.csv", b"a,b\n1,2\n");
        a.on_key(key('='));
        a.resize(70, 20);
        let s = screen(&mut a).join("\n");
        assert!(
            s.contains("FILE INFORMATION")
                && s.contains("CSV table, 2 columns")
                && s.contains("LF (Unix)"),
            "{s}"
        );
        a.on_key(key('x'));
        assert!(
            matches!(a.mode, Mode::Normal) && !a.quit,
            "any key closes the page"
        );
        a.on_key(key('h'));
        assert!(matches!(a.mode, Mode::Help { .. }));
        a.on_key(key('x'));
        a.on_key(key('H'));
        assert!(a.view.hex);
    }

    #[test]
    fn draw_renders_file_text() {
        let mut a = app(b"hello from lyst\n", opts());
        let mut out = Vec::new();
        a.draw(&mut out).unwrap();
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("hello from lyst"));
    }

    #[test]
    fn mime_types_from_contents() {
        assert_eq!(
            mime_type(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            "image/png (.png)"
        );
        assert_eq!(
            mime_type(&[0x1f, 0x8b, 8, 4, 0, 0, 0, 0]),
            "application/gzip (.gz)"
        );
        assert_eq!(mime_type(b"%PDF-1.7\n"), "application/pdf (.pdf)");
        assert_eq!(
            mime_type(b"name,age\nAnn,34\n"),
            "not recognized from its contents"
        );
        assert_eq!(mime_type(b""), "not recognized from its contents");
    }

    #[test]
    fn capital_k_picks_a_theme_previewed_on_the_file() {
        let rust = b"fn main() {\n    let s = \"hi\"; // greet\n}\n";
        let first_spans = |a: &mut App| {
            let h = a.view.hl.as_mut().expect("Rust is highlighted");
            h.spans(&a.doc, 1).iter().map(|s| s.fg).collect::<Vec<_>>()
        };
        // Highlighting off: the picker turns it on while open.
        let mut a = app(b"", opts());
        a.doc = Document::from_bytes("main.rs", rust.to_vec());
        a.view = a.fresh_view();
        let ansi = first_spans(&mut a);
        a.on_key(key('K'));
        assert!(a.opts.highlight.enabled);
        let s = screen(&mut a);
        assert!(s[0].ends_with("Themes"), "status: {}", s[0]);
        let title = s
            .iter()
            .position(|r| r.starts_with(" Theme: ansi"))
            .unwrap_or_else(|| panic!("no title row: {s:#?}"));
        assert!(
            s[title + 1..].iter().any(|r| r.contains(highlight::SAMPLE)),
            "samples: {s:?}"
        );
        assert!(s[24].contains("Enter Keep"), "bottom: {}", s[24]);
        // The file stays in view above the picker.
        assert_eq!(s[1], "fn main() {");

        // Moving previews the theme on the file; a letter jumps by name.
        a.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_ne!(a.opts.highlight.current_theme(), "ansi");
        a.on_key(key('M'));
        assert!(
            a.opts.highlight.current_theme().starts_with('M'),
            "{}",
            a.opts.highlight.current_theme()
        );
        assert_ne!(
            first_spans(&mut a),
            ansi,
            "the file is shown in the new theme"
        );

        // Esc goes back to the theme, and highlighting, from before.
        a.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(a.mode, Mode::Normal));
        assert!(!a.opts.highlight.enabled && a.opts.highlight.theme_name().is_none());
        assert_eq!(first_spans(&mut a), ansi);

        // Enter keeps the theme, as if chosen with --theme, so Ctrl-S saves it.
        a.on_key(key('K'));
        a.on_key(key('M'));
        let chosen = a.opts.highlight.current_theme().to_string();
        a.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(a.mode, Mode::Normal));
        assert_eq!(a.opts.highlight.theme_name(), Some(chosen.as_str()));
        assert!(a.opts.highlight.enabled);
        assert!(
            a.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("Ctrl-S")),
            "{:?}",
            a.message
        );

        // A file that isn't highlighted still gets the samples, with a note.
        let mut a = named("people.csv", b"name,age\nann,3\n");
        a.on_key(key('K'));
        let s = screen(&mut a);
        assert!(s.iter().any(|r| r.contains("isn't highlighted")), "{s:?}");
    }
}
