//! The file browser's preview pane: what the selected entry holds, shown
//! beside the list.
//!
//! A preview is read on a thread of its own ([`Loader`]), so moving
//! through the list never waits on a file: a slow preprocessor, a big
//! compressed file or a hung network mount. It starts once the selection
//! has stayed put for a moment, stops when the selection moves on, and
//! reads within [`Limits::PREVIEW`]: the start of a plain file
//! (memory-mapped), the first few MB of a compressed file, the first
//! thousand entries of an archive. Pipes and devices are never opened.
//! The view itself is built on the UI thread from what was read.

use crate::app::{App, Options};
use crate::browser::{Entry, Listing};
use crate::doc::Document;
use crate::job::{Job, Limits};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// The most of a plain file a preview reads.
pub const MAX_BYTES: u64 = 1 << 20;

/// The most directory entries a preview reads.
const MAX_ENTRIES: usize = 10_000;

/// Data files that are read whole to be converted (spreadsheets, NumPy and
/// R files) are previewed only up to this size.
const MAX_WHOLE: u64 = 50 << 20;

/// How long the selection stays put before its preview is read, so holding
/// an arrow key doesn't start a read for every file passed.
const SETTLE: Duration = Duration::from_millis(80);

/// When the pane says it's loading, rather than flashing that for quick
/// loads.
pub const SAY_LOADING: Duration = Duration::from_millis(300);

/// The most preview threads at once. One that doesn't notice it was
/// canceled (a reader stuck in a damaged file, a hung mount) is left to
/// finish alone; past this many, no more are started until some finish.
const MAX_THREADS: usize = 3;

/// What a preview thread read.
pub enum Loaded {
    /// A document to view, and the file's size.
    Doc(Box<Document>, String),
    /// A description: what the title says after the name, and lines.
    Lines(String, Vec<String>),
    /// A folder: what the title says after the name, and its first entries.
    Dir(String, Vec<Entry>),
    /// An image: its metadata table, the picture, and the file's size.
    Image(Box<Document>, crate::picture::Picture, String),
    /// A comic book: its listing, its cover, and what the title says
    /// after the name.
    Cover(Box<Document>, crate::picture::Picture, String),
}

pub enum Content {
    /// The file as the viewer shows it.
    View(Box<App>),
    /// A description, one line per row.
    Lines(Vec<String>),
    /// A folder's first entries, listed as the browser lists them.
    Dir(Vec<Entry>),
    /// An image, with its metadata table under it if there's room.
    Image(crate::picture::Picture, Option<Box<App>>),
}

pub struct Preview {
    pub path: PathBuf,
    /// What the pane's title says after the name.
    pub about: String,
    /// Why it isn't all there (cut short for the preview, or damaged).
    pub note: Option<String>,
    /// Whether the document is what the viewer would show too: converted
    /// (decompressed, listed, preprocessed, read as a table) and nothing
    /// cut short, so Enter can show it without reading the file again. A
    /// plain file isn't: the viewer maps all of it, and follows it.
    pub complete: bool,
    /// The entry's size and modification time when it was read, to tell
    /// whether a kept preview still holds.
    pub stamp: Stamp,
    pub content: Content,
}

impl Content {
    /// The viewer of a sound file whose waveform is still filling in.
    pub fn filling(&self) -> bool {
        matches!(self, Content::View(app) if app.wave_filling())
    }
}

/// A file's size and modification time.
pub type Stamp = (Option<u64>, Option<std::time::SystemTime>);

impl Preview {
    /// The preview of what was read from `path`, laid out for the `w` × `h`
    /// area at column `x`, row `y`.
    pub fn new(
        path: PathBuf,
        loaded: Loaded,
        opts: &Options,
        (x, y, w, h): (usize, usize, usize, usize),
    ) -> Preview {
        match loaded {
            Loaded::Doc(doc, size) => {
                let note = doc.note.clone();
                let converted = doc.compressed.is_some()
                    || doc.archive.is_some()
                    || doc.table.is_some()
                    || doc.filter.is_some()
                    || doc.converted.is_some()
                    || doc.reformatted.is_some();
                let complete = converted && note.is_none();
                let app = App::preview(*doc, opts.clone(), x, y, w, h);
                let mut about = app.view_labels().join("  ");
                if !about.is_empty() {
                    about.push_str("  ");
                }
                about.push_str(&size);
                Preview {
                    path,
                    about,
                    note,
                    complete,
                    stamp: (None, None),
                    content: Content::View(Box::new(app)),
                }
            }
            Loaded::Image(doc, picture, size) => {
                let used = picture.rows.len() + 1;
                let (pw, ph) = picture.size;
                let about = format!(
                    "{}  {pw} × {ph}  {size}",
                    doc.table.as_ref().map_or("image", |(f, _)| f.label)
                );
                let table = (h > used + 1)
                    .then(|| Box::new(App::preview(*doc, opts.clone(), x, y + used, w, h - used)));
                Preview {
                    path,
                    about,
                    note: None,
                    complete: false,
                    stamp: (None, None),
                    content: Content::Image(picture, table),
                }
            }
            Loaded::Cover(doc, picture, about) => {
                let used = picture.rows.len() + 1;
                let table = (h > used + 1)
                    .then(|| Box::new(App::preview(*doc, opts.clone(), x, y + used, w, h - used)));
                Preview {
                    path,
                    about,
                    note: None,
                    complete: false,
                    stamp: (None, None),
                    content: Content::Image(picture, table),
                }
            }
            Loaded::Lines(about, lines) => Preview {
                path,
                about,
                note: None,
                complete: false,
                stamp: (None, None),
                content: Content::Lines(lines),
            },
            Loaded::Dir(about, entries) => Preview {
                path,
                about,
                note: None,
                complete: false,
                stamp: (None, None),
                content: Content::Dir(entries),
            },
        }
    }
}

/// Reads what the preview of `path` shows, within this thread's job's
/// limits, for a pane `cells` (columns, rows) in size. A folder is listed
/// as `listing` says, as the browser lists it.
pub fn read(path: &Path, listing: &Listing, (cols, rows): (usize, usize)) -> Loaded {
    let lines = |about: String, lines: Vec<String>| Loaded::Lines(about, lines);
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return lines(String::new(), vec![format!("Can't read it: {e}")]),
    };
    if meta.is_dir() {
        return match crate::browser::read_entries(path, listing, MAX_ENTRIES) {
            Ok(mut l) => {
                let count = l.entries.len();
                let plus = if l.more { "+" } else { "" };
                let about = format!(
                    "{count}{plus} {}",
                    if count == 1 && !l.more {
                        "entry"
                    } else {
                        "entries"
                    }
                );
                l.entries.truncate(rows);
                Loaded::Dir(about, l.entries)
            }
            Err(e) => lines(String::new(), vec![format!("Can't list it: {e}")]),
        };
    }
    if !meta.is_file() {
        // Reading a pipe could wait forever, and a device could be endless.
        return lines(
            String::new(),
            vec![
                special_kind(&meta).into(),
                String::new(),
                "Enter reads it".into(),
            ],
        );
    }
    let size = crate::compress::size(meta.len());
    if meta.len() > MAX_WHOLE
        && let Some(kind) = read_whole(path)
    {
        let text = format!("{kind}: too large to preview");
        return lines(size, vec![text, String::new(), "Enter to view it".into()]);
    }
    let picture = crate::picture::is_image(path)
        .then(|| crate::picture::load(path, cols, crate::picture::rows_for(rows)).ok())
        .flatten();
    match crate::data::contained(|| {
        crate::app::load_head(path, MAX_BYTES).map(crate::app::auto_reformat)
    }) {
        Ok(doc) => match picture {
            Some(p) => Loaded::Image(Box::new(doc), p, size),
            None => match cover(&doc, (cols, rows)) {
                Some((p, pages)) => {
                    let label = doc.archive.as_ref().map_or("comic", |a| a.kind.label());
                    let about = format!(
                        "{label} comic  {}  {size}",
                        crate::data::plural(pages, "page", "pages")
                    );
                    Loaded::Cover(Box::new(doc), p, about)
                }
                None => Loaded::Doc(Box::new(doc), size),
            },
        },
        Err(e) if e.kind() == io::ErrorKind::Interrupted => lines(size, vec!["Canceled".into()]),
        Err(e) => lines(size, vec![format!("Can't read it: {e}")]),
    }
}

/// A comic book's cover, fitted to a pane `cells` in size, and its page
/// count, if `doc` is a comic book's listing.
fn cover(doc: &Document, (cols, rows): (usize, usize)) -> Option<(crate::picture::Picture, usize)> {
    let index = doc
        .archive
        .as_ref()
        .filter(|i| crate::comic::is_comic(&doc.name, i))?
        .clone();
    let pages = crate::comic::pages(&index).len();
    let read = crate::preprocess::with_progress("Opening", &doc.name, move |cancel| {
        crate::comic::cover(&index, cancel)
    });
    let bytes = read.ok()?.ok()??;
    let decoded = crate::picture::decode_bytes(&bytes).ok()?;
    Some((decoded.fit(cols, crate::picture::rows_for(rows)), pages))
}

/// The kind of data file `path` is, if lyst reads it whole to show it.
fn read_whole(path: &Path) -> Option<&'static str> {
    use crate::data::Kind;
    let origin = crate::archive::Origin::file(path).ok()?;
    match crate::data::detect(&origin)? {
        k @ (Kind::Book(_) | Kind::Npy | Kind::Npz | Kind::R) => {
            Some(crate::archive::Kind::Data(k).label())
        }
        _ => None,
    }
}

/// Reads previews on threads of their own, one wanted at a time.
pub struct Loader {
    limits: Limits,
    /// The path asked for, and when, until its preview arrives.
    asked: Option<(PathBuf, Instant)>,
    running: Option<Running>,
    /// Preview threads still running, canceled ones included.
    threads: Arc<AtomicUsize>,
    /// Previews started, for tests.
    started: usize,
}

struct Running {
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Loaded>,
}

impl Loader {
    pub fn new(limits: Limits) -> Loader {
        Loader {
            limits,
            asked: None,
            running: None,
            threads: Arc::new(AtomicUsize::new(0)),
            started: 0,
        }
    }

    /// Asks for `path`'s preview, dropping any other asked for.
    pub fn request(&mut self, path: &Path) {
        if self.asked.as_ref().is_some_and(|(p, _)| p == path) {
            return;
        }
        self.cancel();
        self.asked = Some((path.to_owned(), Instant::now()));
    }

    /// Drops the preview asked for, stopping its thread.
    pub fn cancel(&mut self) {
        if let Some(r) = self.running.take() {
            r.cancel.store(true, Ordering::Relaxed);
        }
        self.asked = None;
    }

    /// Whether previews run the input preprocessor.
    pub fn preprocesses(&self) -> bool {
        self.limits.preprocess
    }

    /// The path whose preview is being waited for.
    pub fn asked(&self) -> Option<&Path> {
        self.asked.as_ref().map(|(p, _)| p.as_path())
    }

    /// How long ago the preview being waited for was asked for.
    pub fn waited(&self) -> Option<Duration> {
        self.asked.as_ref().map(|(_, t)| t.elapsed())
    }

    /// Whether the preview waits because too many earlier ones are still
    /// running.
    pub fn stuck(&self) -> bool {
        self.running.is_none()
            && self.waited().is_some_and(|w| w >= SETTLE)
            && self.threads.load(Ordering::Relaxed) >= MAX_THREADS
    }

    /// Starts the read once the selection has settled, and returns the
    /// preview asked for once it's read.
    pub fn poll(&mut self, listing: &Listing, cells: (usize, usize)) -> Option<(PathBuf, Loaded)> {
        let (path, asked) = self.asked.clone()?;
        if let Some(r) = &self.running {
            let loaded = match r.rx.try_recv() {
                Ok(l) => l,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Loaded::Lines(String::new(), vec!["The preview failed".into()])
                }
            };
            self.running = None;
            self.asked = None;
            return Some((path, loaded));
        }
        if asked.elapsed() >= SETTLE && self.threads.load(Ordering::Relaxed) < MAX_THREADS {
            self.start(path, listing.clone(), cells);
        }
        None
    }

    fn start(&mut self, path: PathBuf, listing: Listing, cells: (usize, usize)) {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let job = Job {
            cancel: cancel.clone(),
            limits: self.limits,
        };
        let threads = self.threads.clone();
        threads.fetch_add(1, Ordering::Relaxed);
        self.started += 1;
        let spawned = std::thread::Builder::new()
            .name("preview".into())
            .spawn(move || {
                struct Done(Arc<AtomicUsize>);
                impl Drop for Done {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::Relaxed);
                    }
                }
                let _done = Done(threads);
                let loaded = crate::job::run(job, || read(&path, &listing, cells));
                let _ = tx.send(loaded);
            });
        if spawned.is_err() {
            self.threads.fetch_sub(1, Ordering::Relaxed);
        }
        self.running = Some(Running { cancel, rx });
    }
}

#[cfg(unix)]
fn special_kind(meta: &fs::Metadata) -> &'static str {
    use std::os::unix::fs::FileTypeExt;
    let t = meta.file_type();
    if t.is_fifo() {
        "A named pipe"
    } else if t.is_socket() {
        "A socket"
    } else if t.is_char_device() || t.is_block_device() {
        "A device"
    } else {
        "Not a regular file"
    }
}

#[cfg(not(unix))]
fn special_kind(_: &fs::Metadata) -> &'static str {
    "Not a regular file"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Job;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lyst-preview-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// What `read` gives for `path` in a preview's job, `rows` rows high.
    fn read_rows(path: &Path, hidden: bool, rows: usize) -> Preview {
        let job = Job {
            cancel: Arc::new(AtomicBool::new(false)),
            limits: Limits::PREVIEW,
        };
        let loaded = crate::job::run(job, || read(path, &Listing::plain(hidden), (40, rows)));
        Preview::new(
            path.to_owned(),
            loaded,
            &crate::app::test_options(),
            (0, 0, 40, rows),
        )
    }

    fn preview(path: &Path) -> Preview {
        read_rows(path, false, 10)
    }

    fn lines(p: &Preview) -> &[String] {
        match &p.content {
            Content::Lines(l) => l,
            _ => panic!("expected a description, got: {}", p.about),
        }
    }

    /// A folder preview's entries, as labeled in the list.
    fn names(p: &Preview) -> Vec<String> {
        match &p.content {
            Content::Dir(e) => e.iter().map(Entry::label).collect(),
            _ => panic!("expected a folder, got: {}", p.about),
        }
    }

    fn viewed(p: &Preview) -> bool {
        matches!(p.content, Content::View(_))
    }

    #[test]
    fn text_files_are_viewed_and_big_ones_cut_short() {
        let d = scratch("text");
        fs::write(d.join("t.csv"), "a,b\n1,2\n").unwrap();
        let p = preview(&d.join("t.csv"));
        assert!(viewed(&p));
        assert_eq!((p.about.as_str(), &p.note), ("CSV  8 bytes", &None));

        let big: String = (0..300_000).map(|i| format!("{i}\n")).collect();
        fs::write(d.join("big.txt"), &big).unwrap();
        let p = preview(&d.join("big.txt"));
        assert_eq!(p.about, "1.9M");
        assert_eq!(p.note.as_deref(), Some("Showing the first 1.0M of 1.9M"));
    }

    #[test]
    fn converted_files_are_shown_within_the_preview_limits() {
        use std::io::Write;
        let d = scratch("converted");
        let gz = |text: &[u8]| {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(text).unwrap();
            e.finish().unwrap()
        };
        fs::write(d.join("t.csv.gz"), gz(b"a,b\n1,2\n")).unwrap();
        let p = preview(&d.join("t.csv.gz"));
        assert!(viewed(&p));
        assert!(p.about.starts_with("gzip  CSV"), "{}", p.about);

        // Decompressed only as far as a preview needs.
        let big: Vec<u8> = (0..2_000_000)
            .flat_map(|i: u32| format!("{i}\n").into_bytes())
            .collect();
        fs::write(d.join("big.txt.gz"), gz(&big)).unwrap();
        let p = preview(&d.join("big.txt.gz"));
        assert!(
            p.note
                .as_deref()
                .unwrap()
                .starts_with("Showing the first 4.0M of the decompressed file"),
            "{:?}",
            p.note
        );

        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        for (f, about) in [
            ("reads.bam", "BAM"),
            ("project.zip", "zip"),
            ("study.xlsx", "xlsx"),
            ("tone.flac", "FLAC"),
        ] {
            let p = preview(&samples.join(f));
            assert!(viewed(&p), "{f}");
            assert!(p.about.contains(about), "{f}: {}", p.about);
        }
    }

    #[test]
    fn images_are_drawn_over_their_metadata() {
        let photo = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/photo.jpg");
        let p = read_rows(&photo, false, 21);
        assert_eq!(p.about, "JPEG  64 × 48  1344 bytes");
        let Content::Image(picture, table) = &p.content else {
            panic!("not a picture")
        };
        // Two thirds of the rows: 14 rows of cells, 28 pixels down; 64 × 48
        // scaled to that is 37 × 28, within the 40 columns.
        assert_eq!((picture.rows.len(), picture.rows[0].len()), (14, 37));
        assert!(table.is_some());
        // A short pane has room for the picture only.
        let Content::Image(picture, table) = read_rows(&photo, false, 6).content else {
            panic!()
        };
        assert_eq!(picture.rows.len(), 6);
        assert!(table.is_none());
    }

    #[test]
    fn archives_list_their_first_entries_only() {
        let d = scratch("archive");
        let mut tar = tar::Builder::new(Vec::new());
        for i in 0..Limits::PREVIEW.entries + 10 {
            let mut h = tar::Header::new_gnu();
            h.set_size(0);
            h.set_cksum();
            tar.append_data(&mut h, format!("f{i}"), &[][..]).unwrap();
        }
        fs::write(d.join("many.tar"), tar.into_inner().unwrap()).unwrap();
        let job = Job {
            cancel: Arc::new(AtomicBool::new(false)),
            limits: Limits::PREVIEW,
        };
        let Loaded::Doc(doc, _) = crate::job::run(job, || {
            read(&d.join("many.tar"), &Listing::plain(false), (40, 10))
        }) else {
            panic!()
        };
        let text = String::from_utf8_lossy(&doc.all()).into_owned();
        assert!(
            text.contains("\n# Listing only the first 1000 entries\n"),
            "{}",
            &text[..200]
        );
        assert!(text.contains("f999\n") && !text.contains("f1000"));
    }

    #[test]
    fn big_files_read_whole_are_described() {
        let d = scratch("whole");
        let f = fs::File::create(d.join("big.npy")).unwrap();
        use std::io::Write;
        (&f).write_all(b"\x93NUMPY").unwrap();
        f.set_len(MAX_WHOLE + 1).unwrap();
        let p = preview(&d.join("big.npy"));
        assert_eq!(lines(&p)[0], "npy: too large to preview");
    }

    #[test]
    fn directories_list_directories_first_without_dotfiles() {
        let d = scratch("dir");
        fs::create_dir(d.join("zdir")).unwrap();
        for f in ["b.txt", "A.txt", ".hidden"] {
            fs::write(d.join(f), "").unwrap();
        }
        let p = preview(&d);
        assert_eq!(p.about, "3 entries");
        assert_eq!(names(&p), ["zdir/", "A.txt", "b.txt"]);
        let p = read_rows(&d, true, 2);
        assert_eq!(p.about, "4 entries");
        assert_eq!(names(&p), ["zdir/", ".hidden"]);
        assert!(lines(&preview(&d.join("missing")))[0].starts_with("Can't read it"));
    }

    #[cfg(unix)]
    #[test]
    fn named_pipes_are_not_opened() {
        let d = scratch("fifo");
        let fifo = d.join("p");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        // Opening the pipe would wait for a writer forever.
        assert_eq!(
            lines(&preview(&fifo)),
            ["A named pipe", "", "Enter reads it"]
        );
    }

    /// Polls `l` until it gives a preview, or panics after a few seconds.
    fn wait(l: &mut Loader) -> PathBuf {
        let give_up = Instant::now() + Duration::from_secs(5);
        while Instant::now() < give_up {
            if let Some((p, _)) = l.poll(&Listing::plain(false), (40, 10)) {
                return p;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no preview");
    }

    #[test]
    fn the_loader_reads_once_the_selection_settles() {
        let d = scratch("loader");
        for i in 0..50 {
            fs::write(d.join(format!("{i}.txt")), "x").unwrap();
        }
        let mut l = Loader::new(Limits::PREVIEW);
        assert!(l.poll(&Listing::plain(false), (40, 10)).is_none());
        // Passing through 50 files quickly reads only the one stopped on.
        for i in 0..50 {
            l.request(&d.join(format!("{i}.txt")));
            assert!(l.poll(&Listing::plain(false), (40, 10)).is_none());
        }
        assert_eq!(l.asked(), Some(d.join("49.txt").as_path()));
        assert_eq!(wait(&mut l), d.join("49.txt"));
        assert_eq!(l.started, 1);
        assert!(l.asked().is_none() && l.waited().is_none());

        // Moving on drops the one being read: only the new one arrives.
        l.request(&d.join("1.txt"));
        std::thread::sleep(SETTLE);
        assert!(l.poll(&Listing::plain(false), (40, 10)).is_none());
        assert_eq!(l.started, 2);
        l.request(&d.join("2.txt"));
        assert_eq!(wait(&mut l), d.join("2.txt"));
        assert_eq!(l.started, 3);

        // Asking again for the one being waited for doesn't start over.
        l.request(&d.join("3.txt"));
        std::thread::sleep(SETTLE);
        l.request(&d.join("3.txt"));
        assert_eq!(wait(&mut l), d.join("3.txt"));
        assert_eq!(l.started, 4);
        l.cancel();
        assert!(l.poll(&Listing::plain(false), (40, 10)).is_none());
    }
}
