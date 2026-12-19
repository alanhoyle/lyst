//! Comic books: .cbz, .cbr, .cb7 and .cbt files, which are zip, RAR, 7z and
//! tar archives of page images, often with a ComicInfo.xml describing the
//! issue. They're listed as archives are, with the page count and what
//! ComicInfo.xml says in the summary; the preview shows the cover.

use crate::archive::{self, Contents, Entry, Index};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;

/// Whether `name` is a comic book's, by its extension.
pub fn is_comic_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".cbz", ".cbr", ".cb7", ".cbt"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// Whether the archive `index`, named `name`, is a comic book: named as one,
/// or holding a ComicInfo.xml.
pub fn is_comic(name: &str, index: &Index) -> bool {
    is_comic_name(name) || comic_info(index).is_some()
}

/// The archive's pages, in reading order: its images, sorted by name the
/// way people number pages (2 before 10), leaving out what macOS adds.
pub fn pages(index: &Index) -> Vec<&Entry> {
    let mut pages: Vec<&Entry> = index
        .entries
        .iter()
        .filter(|e| !e.is_dir && e.link.is_none() && is_page(&e.name))
        .collect();
    pages.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    pages
}

fn is_page(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    if name.starts_with("__MACOSX/") || base.starts_with("._") {
        return false;
    }
    let lower = base.to_ascii_lowercase();
    [
        ".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".tif", ".tiff",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
}

/// Compares names with runs of digits taken as numbers, ignoring case.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let da = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let db = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let (na, nb) = (trim_zeros(&a[..da]), trim_zeros(&b[..db]));
                let order = na
                    .len()
                    .cmp(&nb.len())
                    .then_with(|| na.cmp(nb))
                    .then_with(|| da.cmp(&db));
                if order.is_ne() {
                    return order;
                }
                (a, b) = (&a[da..], &b[db..]);
            }
            (Some(x), Some(y)) => {
                let order = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if order.is_ne() {
                    return order;
                }
                (a, b) = (&a[1..], &b[1..]);
            }
        }
    }
}

fn trim_zeros(digits: &[u8]) -> &[u8] {
    let zeros = digits.iter().take_while(|&&c| c == b'0').count();
    &digits[zeros.min(digits.len().saturating_sub(1))..]
}

/// The archive's ComicInfo.xml, at its top or in its one folder.
fn comic_info(index: &Index) -> Option<&Entry> {
    index.entries.iter().find(|e| {
        let name = e.name.trim_start_matches('/');
        !e.is_dir
            && name
                .rsplit('/')
                .next()
                .is_some_and(|b| b.eq_ignore_ascii_case("ComicInfo.xml"))
            && name.matches('/').count() <= 1
    })
}

/// The bytes of the entry `e`, read whole.
pub fn read_entry(index: &Index, e: &Entry, cancel: &AtomicBool) -> io::Result<Vec<u8>> {
    match archive::open(index, e, cancel)? {
        Contents::Bytes(b) => Ok(b),
        Contents::Range { path, start, len } => {
            let mut f = std::fs::File::open(path)?;
            f.seek(SeekFrom::Start(start))?;
            let mut v = Vec::with_capacity(len as usize);
            f.take(len).read_to_end(&mut v)?;
            Ok(v)
        }
        _ => Err(io::Error::other("not a file")),
    }
}

/// The cover: the first page's bytes, if there are pages.
pub fn cover(index: &Index, cancel: &AtomicBool) -> io::Result<Option<Vec<u8>>> {
    match pages(index).first() {
        Some(e) => read_entry(index, e, cancel).map(Some),
        None => Ok(None),
    }
}

/// Adds the page count and what ComicInfo.xml says to the summary of the
/// listing `text` of a comic book, `index`'s.
pub fn annotate(text: &mut Vec<u8>, index: &mut Index, cancel: &AtomicBool) {
    let pages = pages(index).len();
    let mut lines = vec![format!(
        "# Comic book: {}",
        crate::data::plural(pages, "page", "pages")
    )];
    if let Some(e) = comic_info(index)
        && let Ok(xml) = read_entry(index, e, cancel)
    {
        lines.extend(
            info_lines(&String::from_utf8_lossy(&xml))
                .into_iter()
                .map(|(k, v)| format!("# {k}: {v}")),
        );
    }
    let at = text
        .iter()
        .position(|&b| b == b'\n')
        .map_or(text.len(), |p| p + 1);
    let mut added = Vec::new();
    for l in &lines {
        archive::clean_into(&mut added, l.as_bytes());
        added.push(b'\n');
    }
    text.splice(at..at, added);
    index.first_row += lines.len();
}

/// What ComicInfo.xml says, as labeled lines in a fixed order: the issue,
/// its people and its summary.
fn info_lines(xml: &str) -> Vec<(&'static str, String)> {
    let get = |tag: &str| element(xml, tag).filter(|v| !v.is_empty());
    let mut out = Vec::new();
    // "Batman #12 (Vol. 3)", then the issue's own title.
    if let Some(series) = get("Series") {
        let mut s = series;
        if let Some(n) = get("Number") {
            s += &format!(" #{n}");
        }
        if let Some(v) = get("Volume") {
            s += &format!(" (Vol. {v})");
        }
        out.push(("Series", s));
    }
    if let Some(t) = get("Title") {
        out.push(("Title", t));
    }
    let date = match (get("Year"), get("Month"), get("Day")) {
        (Some(y), Some(m), Some(d)) => Some(format!("{y}-{m:0>2}-{d:0>2}")),
        (Some(y), Some(m), None) => Some(format!("{y}-{m:0>2}")),
        (Some(y), ..) => Some(y),
        _ => None,
    };
    if let Some(d) = date {
        out.push(("Published", d));
    }
    for (tag, label) in [
        ("Publisher", "Publisher"),
        ("Writer", "Writer"),
        ("Penciller", "Penciller"),
        ("Inker", "Inker"),
        ("Colorist", "Colorist"),
        ("Letterer", "Letterer"),
        ("CoverArtist", "Cover"),
        ("Editor", "Editor"),
        ("Genre", "Genre"),
        ("Characters", "Characters"),
        ("LanguageISO", "Language"),
        ("Summary", "Summary"),
    ] {
        if let Some(v) = get(tag) {
            out.push((label, v));
        }
    }
    out
}

/// The text of the first `<tag>...</tag>` in `xml`, unescaped, with runs of
/// white space (line breaks included) made single spaces.
fn element(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    let raw = &xml[start..end];
    let raw = raw
        .strip_prefix("<![CDATA[")
        .and_then(|r| r.strip_suffix("]]>"))
        .map_or_else(|| unescape(raw), str::to_string);
    Some(raw.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// XML's character references and the five named entities.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(semi) = rest.find(';').filter(|&j| j <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..semi];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn pages_are_in_the_order_people_number_them() {
        let mut names = vec!["p10.jpg", "p2.jpg", "P1.png", "p02b.jpg", "cover.JPG"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            ["cover.JPG", "P1.png", "p2.jpg", "p02b.jpg", "p10.jpg"]
        );
        assert!(is_page("Issue 1/001.jpg"));
        assert!(!is_page("__MACOSX/Issue 1/._001.jpg"));
        assert!(!is_page("._001.jpg"));
        assert!(!is_page("ComicInfo.xml"));
    }

    #[test]
    fn comic_info_is_read_into_labeled_lines() {
        let xml = r#"<?xml version="1.0"?>
<ComicInfo xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Title>The &quot;Long&quot; Night</Title>
  <Series>Night &amp; Day</Series>
  <Number>12</Number>
  <Volume>3</Volume>
  <Year>2021</Year>
  <Month>4</Month>
  <Writer>A. Writer</Writer>
  <Penciller></Penciller>
  <Summary><![CDATA[Two lines
   of <summary>.]]></Summary>
  <LanguageISO>en</LanguageISO>
</ComicInfo>"#;
        let lines = info_lines(xml);
        assert_eq!(
            lines,
            [
                ("Series", "Night & Day #12 (Vol. 3)".to_string()),
                ("Title", "The \"Long\" Night".into()),
                ("Published", "2021-04".into()),
                ("Writer", "A. Writer".into()),
                ("Language", "en".into()),
                ("Summary", "Two lines of <summary>.".into()),
            ]
        );
        assert_eq!(unescape("a &#233;&#xe9; &bogus; & b"), "a éé &bogus; & b");
    }

    /// A comic book of three pages (the sample photo) and a ComicInfo.xml,
    /// as a CBR (RAR 5) or a CBT (tar), its pages out of order.
    pub(crate) fn sample(tag: &str, ext: &str) -> std::path::PathBuf {
        let photo =
            std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/samples/photo.jpg")).unwrap();
        let info = b"<ComicInfo><Series>Sample</Series><Number>1</Number><Writer>Someone</Writer></ComicInfo>".to_vec();
        let files = [
            ("p10.jpg", photo.clone()),
            ("ComicInfo.xml", info),
            ("p2.jpg", photo.clone()),
            ("p1.jpg", photo),
        ];
        let path =
            std::env::temp_dir().join(format!("lyst-comic-{tag}-{}.{ext}", std::process::id()));
        let bytes = if ext == "cbr" {
            let mut b = rars::Builder::new(rars::ArchiveVersion::Rar50);
            for (n, d) in &files {
                b.add_bytes(n.as_bytes().to_vec(), d.clone(), None, None)
                    .unwrap();
            }
            b.to_bytes().unwrap()
        } else {
            let mut t = tar::Builder::new(Vec::new());
            for (n, d) in &files {
                let mut h = tar::Header::new_gnu();
                h.set_size(d.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                t.append_data(&mut h, n, &d[..]).unwrap();
            }
            t.into_inner().unwrap()
        };
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_comic_previews_as_its_cover_and_lists_its_details() {
        use crate::preview::{Loaded, read};
        for (ext, label) in [("cbr", "RAR"), ("cbt", "tar")] {
            let path = sample("cover", ext);
            match read(&path, &crate::browser::Listing::plain(false), (40, 20)) {
                Loaded::Cover(doc, picture, about) => {
                    assert!(
                        about.starts_with(&format!("{label} comic  3 pages  ")),
                        "{about}"
                    );
                    assert_eq!(picture.size, (64, 48));
                    let text = String::from_utf8(doc.all().to_vec()).unwrap();
                    assert!(
                        text.contains(
                            "\n# Comic book: 3 pages\n# Series: Sample #1\n# Writer: Someone\n"
                        ),
                        "{text}"
                    );
                    // The listing's rows still start where its index says.
                    let index = doc.archive.as_ref().unwrap();
                    let first = text.lines().nth(index.first_row).unwrap();
                    assert!(first.ends_with("p10.jpg"), "{first}");
                }
                _ => panic!("{ext}: not previewed as a cover"),
            }
            let _ = std::fs::remove_file(&path);
        }
    }

    /// The sample comic's ComicInfo.xml.
    const SAMPLE_INFO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<ComicInfo xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Title>Signals &amp; Noise</Title>
  <Series>Test Pattern Tales</Series>
  <Number>1</Number>
  <Year>2026</Year>
  <Month>12</Month>
  <Publisher>Sample Press</Publisher>
  <Writer>A. Writer</Writer>
  <Penciller>P. Artist</Penciller>
  <Genre>Science fiction</Genre>
  <LanguageISO>en</LanguageISO>
  <Summary>Three pages, numbered page1, page2 and page10 to show the reading order, which isn't the archive's.</Summary>
  <PageCount>3</PageCount>
</ComicInfo>
"#;

    /// A page of the sample comic: a colored panel with its number in
    /// large digits, as PNG.
    fn sample_page(n: usize) -> Vec<u8> {
        // 3 × 5 digits, a row of bits each.
        const DIGITS: [[u8; 5]; 10] = [
            [7, 5, 5, 5, 7],
            [2, 6, 2, 2, 7],
            [7, 1, 7, 4, 7],
            [7, 1, 7, 1, 7],
            [5, 5, 7, 1, 1],
            [7, 4, 7, 1, 7],
            [7, 4, 7, 5, 7],
            [7, 1, 1, 1, 1],
            [7, 5, 7, 5, 7],
            [7, 5, 7, 1, 7],
        ];
        let (w, h) = (120u32, 180u32);
        let colors = [[230, 90, 70], [70, 150, 220], [90, 190, 110]];
        let bg = colors[(n - 1) % colors.len()];
        let mut img = image::RgbImage::from_fn(w, h, |x, y| {
            let edge = x < 6 || y < 6 || x >= w - 6 || y >= h - 6;
            // Lighter toward the top, as a sky.
            let shade = |c: u8| (c as u32 + (h - y) * 60 / h).min(255) as u8;
            image::Rgb(if edge {
                [20, 20, 20]
            } else {
                [shade(bg[0]), shade(bg[1]), shade(bg[2])]
            })
        });
        let text = n.to_string();
        let scale = 10;
        let width = text.len() as u32 * 4 * scale - scale;
        let (x0, y0) = ((w - width) / 2, (h - 5 * scale) / 2);
        for (i, d) in text.bytes().enumerate() {
            let glyph = DIGITS[(d - b'0') as usize];
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..3 {
                    if bits & (4 >> col) != 0 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                let x = x0 + (i as u32 * 4 + col) * scale + dx;
                                img.put_pixel(
                                    x,
                                    y0 + row as u32 * scale + dy,
                                    image::Rgb([250, 250, 250]),
                                );
                            }
                        }
                    }
                }
            }
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    /// Writes samples/comic.cbz, .cbr, .cb7 and .cbt: the same three pages
    /// and ComicInfo.xml, the pages stored out of reading order.
    #[test]
    #[ignore]
    fn make_sample_comics() {
        let files: Vec<(String, Vec<u8>)> = vec![
            ("Issue 1/page10.png".into(), sample_page(10)),
            (
                "Issue 1/ComicInfo.xml".into(),
                SAMPLE_INFO.as_bytes().to_vec(),
            ),
            ("Issue 1/page1.png".into(), sample_page(1)),
            ("Issue 1/page2.png".into(), sample_page(2)),
        ];
        let out = |ext: &str| format!("{}/samples/comic.{ext}", env!("CARGO_MANIFEST_DIR"));
        // Zip, as most .cbz files are written: stored, the pictures being
        // compressed already.
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in &files {
            zip.start_file(name.as_str(), stored).unwrap();
            std::io::Write::write_all(&mut zip, data).unwrap();
        }
        std::fs::write(out("cbz"), zip.finish().unwrap().into_inner()).unwrap();
        // RAR 5, solid.
        let when = rars::Timestamp::from_unix_seconds(1_796_000_000);
        let mut rar = rars::Builder::new(rars::ArchiveVersion::Rar50).solid(true);
        for (name, data) in &files {
            rar.add_bytes(name.as_bytes().to_vec(), data.clone(), Some(when), None)
                .unwrap();
        }
        std::fs::write(out("cbr"), rar.to_bytes().unwrap()).unwrap();
        // Tar.
        let mut tar = tar::Builder::new(Vec::new());
        for (name, data) in &files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_mtime(1_796_000_000);
            h.set_cksum();
            tar.append_data(&mut h, name, &data[..]).unwrap();
        }
        std::fs::write(out("cbt"), tar.into_inner().unwrap()).unwrap();
        // 7z, from a folder of the files.
        let dir = std::env::temp_dir().join(format!("lyst-sample-comic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (name, data) in &files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        sevenz_rust2::compress_to_path(&dir, out("cb7")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sample_comics_have_three_pages_in_reading_order() {
        for ext in ["cbz", "cbr", "cb7", "cbt"] {
            let path = std::path::PathBuf::from(format!(
                "{}/samples/comic.{ext}",
                env!("CARGO_MANIFEST_DIR")
            ));
            let origin = crate::archive::Origin::file(&path).unwrap();
            let kind = crate::archive::detect(&origin).unwrap();
            let (_, index) =
                crate::archive::listing(&origin, kind, &AtomicBool::new(false)).unwrap();
            let names: Vec<&str> = pages(&index).iter().map(|e| e.name.as_str()).collect();
            assert_eq!(
                names,
                [
                    "Issue 1/page1.png",
                    "Issue 1/page2.png",
                    "Issue 1/page10.png"
                ],
                "{ext}"
            );
            assert!(comic_info(&index).is_some(), "{ext}");
        }
    }

    #[test]
    fn comics_are_known_by_name_or_comic_info() {
        assert!(is_comic_name("x/Issue 1.CBR"));
        assert!(is_comic_name("a.cb7") && is_comic_name("a.cbt") && is_comic_name("a.cbz"));
        assert!(!is_comic_name("a.zip"));
    }
}
