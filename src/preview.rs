//! The file browser's preview pane: what the selected entry holds, shown
//! beside the list.
//!
//! Everything here runs on the UI thread as the selection moves, so it only
//! does what's quick whatever the file: it reads the start of a regular
//! file, memory-mapped, and never opens pipes or devices. Files lyst shows
//! by converting them (compressed files, archives, data and media files)
//! are described rather than converted; Enter shows them as usual.

use crate::app::{App, Options};
use crate::doc::Document;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The most of a file a preview reads.
pub const MAX_BYTES: u64 = 1 << 20;

/// The most directory entries a preview reads.
const MAX_ENTRIES: usize = 10_000;

pub enum Content {
    /// The file as the viewer shows it.
    View(Box<App>),
    /// A description, one line per row; the first is a heading.
    Lines(Vec<String>),
}

pub struct Preview {
    pub path: PathBuf,
    /// The file's size and modification time when it was read, to notice
    /// when it changes.
    stamp: Option<(u64, Option<SystemTime>)>,
    /// What the pane's title says after the name.
    pub about: String,
    pub content: Content,
}

impl Preview {
    /// Whether this is still a preview of `path` as it is now.
    pub fn is_current(&self, path: &Path) -> bool {
        self.path == path && self.stamp == stamp(path)
    }
}

fn stamp(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()))
}

/// The preview of `path`, laid out for the `w` × `h` area at column `x`,
/// row `y`. `hidden` says whether a directory's dotfiles are listed.
pub fn load(path: &Path, opts: &Options, hidden: bool, (x, y, w, h): (usize, usize, usize, usize)) -> Preview {
    let lines = |about: String, lines: Vec<String>| Preview {
        path: path.to_owned(),
        stamp: stamp(path),
        about,
        content: Content::Lines(lines),
    };
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return lines(String::new(), vec![format!("Can't read it: {}", e)]),
    };
    if meta.is_dir() {
        return match list_dir(path, hidden, h) {
            Ok((count, more, names)) => {
                let plus = if more { "+" } else { "" };
                let about = format!("{count}{plus} {}", if count == 1 && !more { "entry" } else { "entries" });
                lines(about, names)
            }
            Err(e) => lines(String::new(), vec![format!("Can't list it: {}", e)]),
        };
    }
    if !meta.is_file() {
        // Reading a pipe could wait forever, and a device could be endless.
        return lines(String::new(), vec![special_kind(&meta).into(), String::new(), "Enter reads it".into()]);
    }
    let size = crate::compress::size(meta.len());
    if let Some(kind) = converted_kind(path) {
        return lines(size, vec![kind, String::new(), "Enter to view it".into()]);
    }
    let len = meta.len().min(MAX_BYTES);
    match Document::open_range(path.display().to_string(), path, 0, len) {
        Ok(doc) => {
            let app = App::preview(doc, opts.clone(), x, y, w, h);
            let mut about = app.view_labels().join("  ");
            about.push_str(&format!("  {size}"));
            if meta.len() > len {
                about.push_str(&format!("  (first {})", crate::compress::size(len)));
            }
            Preview { path: path.to_owned(), stamp: stamp(path), about: about.trim_start().to_string(), content: Content::View(Box::new(app)) }
        }
        Err(e) => lines(size, vec![format!("Can't read it: {}", e)]),
    }
}

/// What lyst converts the file at `path` to show it, if anything, judged
/// from its first bytes as `Source::load` judges it.
fn converted_kind(path: &Path) -> Option<String> {
    use crate::archive::{Kind, Origin};
    let origin = Origin::file(path).ok()?;
    if let Some(k) = crate::data::detect(&origin) {
        return Some(match k {
            crate::data::Kind::Media(m) => format!("{} file: shown as its metadata", m.label),
            crate::data::Kind::Bam | crate::data::Kind::Bcf => {
                let text = if k == crate::data::Kind::Bam { "SAM" } else { "VCF" };
                format!("{} file: shown as {text} text", Kind::Data(k).label())
            }
            crate::data::Kind::Npy => "NumPy array: shown as a table".into(),
            _ => Kind::Data(k).describe(),
        });
    }
    if let Some(k) = crate::archive::detect(&origin) {
        return Some(k.describe());
    }
    let mut r = origin.reader().ok()?;
    let head = crate::data::read_up_to(&mut r, 64);
    crate::compress::detect(&head).map(|c| format!("{}-compressed file: shown decompressed", c.label()))
}

/// The number of entries in `dir` (up to `MAX_ENTRIES`, and whether there
/// are more), and the first `rows` names in order, directories first.
fn list_dir(dir: &Path, hidden: bool, rows: usize) -> io::Result<(usize, bool, Vec<String>)> {
    let mut names = Vec::new();
    let mut more = false;
    for (i, e) in fs::read_dir(dir)?.enumerate() {
        if i == MAX_ENTRIES {
            more = true;
            break;
        }
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let is_dir = fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
        names.push((!is_dir, name.to_lowercase(), if is_dir { format!("{name}/") } else { name }));
    }
    let count = names.len();
    names.sort();
    Ok((count, more, names.into_iter().take(rows).map(|(_, _, n)| n).collect()))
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

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lyst-preview-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn preview(path: &Path) -> Preview {
        load(path, &crate::app::test_options(), false, (0, 0, 40, 10))
    }

    fn lines(p: &Preview) -> &[String] {
        match &p.content {
            Content::Lines(l) => l,
            Content::View(_) => panic!("expected a description"),
        }
    }

    #[test]
    fn text_files_are_viewed_and_big_ones_cut_short() {
        let d = scratch("text");
        fs::write(d.join("t.csv"), "a,b\n1,2\n").unwrap();
        let p = preview(&d.join("t.csv"));
        assert!(matches!(p.content, Content::View(_)));
        assert_eq!(p.about, "CSV  8 bytes");

        let big: String = (0..300_000).map(|i| format!("{i}\n")).collect();
        fs::write(d.join("big.txt"), &big).unwrap();
        let p = preview(&d.join("big.txt"));
        assert!(p.about.ends_with("(first 1.0M)"), "{}", p.about);
        assert!(p.is_current(&d.join("big.txt")));
        fs::write(d.join("big.txt"), "changed\n").unwrap();
        assert!(!p.is_current(&d.join("big.txt")));
        assert!(!p.is_current(&d.join("t.csv")));
    }

    #[test]
    fn converted_files_are_described() {
        use std::io::Write;
        let d = scratch("converted");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(b"hello\n").unwrap();
        fs::write(d.join("t.txt.gz"), gz.finish().unwrap()).unwrap();
        assert_eq!(lines(&preview(&d.join("t.txt.gz")))[0], "gzip-compressed file: shown decompressed");

        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        assert_eq!(lines(&preview(&samples.join("reads.bam")))[0], "BAM file: shown as SAM text");
        assert_eq!(lines(&preview(&samples.join("project.zip")))[0], "zip archive (its contents listed; Enter opens one)");
        assert_eq!(lines(&preview(&samples.join("photo.jpg")))[0], "JPEG file: shown as its metadata");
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
        assert_eq!(lines(&p), ["zdir/", "A.txt", "b.txt"]);
        let p = load(&d, &crate::app::test_options(), true, (0, 0, 40, 2));
        assert_eq!(p.about, "4 entries");
        assert_eq!(lines(&p), ["zdir/", ".hidden"]);
        assert!(lines(&preview(&d.join("missing")))[0].starts_with("Can't read it"));
    }

    #[cfg(unix)]
    #[test]
    fn named_pipes_are_not_opened() {
        let d = scratch("fifo");
        let fifo = d.join("p");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        // Opening the pipe would wait for a writer forever.
        assert_eq!(lines(&preview(&fifo)), ["A named pipe", "", "Enter reads it"]);
    }
}
