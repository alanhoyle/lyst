//! Reindents minified JSON and XML. Only line breaks and indentation are
//! added (and whitespace between tokens dropped): keys, numbers, strings,
//! comments and text are copied as they are, so nothing is reordered,
//! respelled or lost, and invalid or cut-off input still comes out laid out.

use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Json,
    Xml,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Json => "JSON",
            Kind::Xml => "XML",
        }
    }
}

const JSON_EXTS: &[&str] = &[
    "json",
    "jsonl",
    "ndjson",
    "geojson",
    "topojson",
    "jsonc",
    "json5",
    "webmanifest",
    "har",
    "ipynb",
];
const XML_EXTS: &[&str] = &[
    "xml", "svg", "plist", "gpx", "kml", "rss", "atom", "xsd", "xsl", "xslt", "wsdl", "csproj",
    "vbproj", "fsproj", "props", "targets", "resx", "xaml", "xlf", "xliff", "pom", "opf", "ncx",
    "tei", "nzb", "graphml", "gexf", "musicxml", "mxl",
];
const COMPRESSED: &[&str] = &["gz", "bgz", "bz2", "xz", "zst", "lzma", "z"];

/// Whether `name` (or, if its extension doesn't say, the bytes `head` it
/// starts with) is JSON or XML. HTML isn't XML here.
pub fn kind(name: &str, head: &[u8]) -> Option<Kind> {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let mut parts = base.rsplit('.');
    let mut ext = parts.next().filter(|_| base.contains('.'));
    if ext.is_some_and(|e| COMPRESSED.contains(&e)) {
        ext = parts.next();
    }
    if let Some(e) = ext {
        if JSON_EXTS.contains(&e) {
            return Some(Kind::Json);
        }
        if XML_EXTS.contains(&e) {
            return Some(Kind::Xml);
        }
    }
    sniff(head)
}

fn sniff(head: &[u8]) -> Option<Kind> {
    let head = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
    let start = head.iter().position(|b| !b.is_ascii_whitespace())?;
    let s = &head[start..];
    let next = || s[1..].iter().copied().find(|b| !b.is_ascii_whitespace());
    match s[0] {
        // Not an RTF document's `{\rtf`, nor an INI file's `[section]`.
        b'{' if matches!(next(), Some(b'"' | b'}') | None) => Some(Kind::Json),
        b'[' if matches!(
            next(),
            Some(b'{' | b'[' | b'"' | b']' | b'-' | b'0'..=b'9') | None
        ) =>
        {
            Some(Kind::Json)
        }
        b'<' => {
            let lower: Vec<u8> = s.iter().take(64).map(u8::to_ascii_lowercase).collect();
            let html = lower.starts_with(b"<!doctype html") || lower.starts_with(b"<html");
            let tag = s
                .get(1)
                .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_');
            (!html && (lower.starts_with(b"<?xml") || lower.starts_with(b"<!doctype") || tag))
                .then_some(Kind::Xml)
        }
        _ => None,
    }
}

/// Whether text starting with `head` looks minified: few line breaks for
/// its length, and a long line. A laid-out file with one long string (a
/// picture in base64, say) has enough line breaks not to count.
pub fn minified(head: &[u8]) -> bool {
    let head = &head[..head.len().min(64 << 10)];
    if head.len() < 1024 {
        return false;
    }
    let mut longest = 0;
    let mut breaks = 0;
    let mut start = 0;
    for p in memchr::memchr_iter(b'\n', head) {
        longest = longest.max(p - start);
        start = p + 1;
        breaks += 1;
    }
    longest = longest.max(head.len() - start);
    longest >= 1024 && breaks * 1024 < head.len()
}

/// Reformatted text.
pub struct Out {
    pub text: Vec<u8>,
    /// For each line of `text`, the offset in the source of what starts it.
    pub src: Vec<usize>,
    /// Whether it stopped at the most bytes asked for.
    pub cut: bool,
}

/// `src` reformatted as `kind`, at most about `max` bytes of it; None if
/// `cancel` was set.
pub fn run(kind: Kind, src: &[u8], max: usize, cancel: &AtomicBool) -> Option<Out> {
    let mut w = Writer {
        src,
        out: Vec::with_capacity(src.len() + src.len() / 4),
        map: Vec::new(),
        max,
        cancel,
        next_check: 1 << 20,
    };
    let done = match kind {
        Kind::Json => json(&mut w),
        Kind::Xml => xml(&mut w),
    };
    match done {
        Stop::Canceled => None,
        stop => Some(Out {
            text: w.out,
            src: w.map,
            cut: stop == Stop::Full,
        }),
    }
}

#[derive(PartialEq, Eq)]
enum Stop {
    Done,
    Full,
    Canceled,
}

/// Most indentation, in columns: very deep nesting is laid out flat
/// beyond it rather than pushed off the screen.
const MAX_INDENT: usize = 120;

struct Writer<'a> {
    src: &'a [u8],
    out: Vec<u8>,
    map: Vec<usize>,
    max: usize,
    cancel: &'a AtomicBool,
    next_check: usize,
}

impl Writer<'_> {
    /// Starts a line at `depth`, for what's at `at` in the source.
    fn line(&mut self, depth: usize, at: usize) {
        if !self.map.is_empty() {
            self.out.push(b'\n');
        }
        self.map.push(at);
        self.out
            .resize(self.out.len() + (depth * 2).min(MAX_INDENT), b' ');
    }

    /// An empty line, for a break between top-level values.
    fn blank(&mut self, at: usize) {
        if !self.map.is_empty() {
            self.out.push(b'\n');
            self.map.push(at);
        }
    }

    /// Copies source bytes `a..b`, noting where lines start in any line
    /// breaks they hold.
    fn put(&mut self, a: usize, b: usize) {
        let piece = &self.src[a..b];
        for p in memchr::memchr_iter(b'\n', piece) {
            self.map.push(a + p + 1);
        }
        self.out.extend_from_slice(piece);
    }

    fn lit(&mut self, s: &[u8]) {
        self.out.extend_from_slice(s);
    }

    /// Why to stop now, if at all: the output is as long as allowed, or
    /// (looked at every megabyte) the work was canceled.
    fn stop(&mut self) -> Option<Stop> {
        if self.out.len() >= self.max {
            return Some(Stop::Full);
        }
        if self.out.len() >= self.next_check {
            self.next_check = self.out.len() + (1 << 20);
            if self.cancel.load(Ordering::Relaxed) {
                return Some(Stop::Canceled);
            }
        }
        None
    }
}

// ---------------------------------------------------------------- JSON

fn json(w: &mut Writer) -> Stop {
    let src = w.src;
    let n = src.len();
    let mut i = 0;
    let mut depth = 0usize;
    // The next token starts a line.
    let mut fresh = true;
    // The last token was a value, so another one (invalid JSON) needs a space.
    let mut after_value = false;
    // A top-level value just ended: another one (JSON Lines) gets a blank line first.
    let mut ended = false;
    let skip_ws = |mut j: usize| {
        while j < n && src[j].is_ascii_whitespace() {
            j += 1;
        }
        j
    };
    while i < n {
        if let Some(stop) = w.stop() {
            return stop;
        }
        let c = src[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if ended && c != b',' {
            w.blank(i);
            fresh = true;
        }
        ended = false;
        // Where the token ends, and what kind it is.
        let (end, token) = match c {
            b'"' => (string_end(src, i), Tok::Value),
            b'{' | b'[' => {
                let close = if c == b'{' { b'}' } else { b']' };
                let j = skip_ws(i + 1);
                if j < n && src[j] == close {
                    (j + 1, Tok::Empty)
                } else {
                    (i + 1, Tok::Open)
                }
            }
            b'}' | b']' => (i + 1, Tok::Close),
            b',' => (i + 1, Tok::Comma),
            b':' => (i + 1, Tok::Colon),
            b'/' if src.get(i + 1) == Some(&b'/') => (
                memchr::memchr(b'\n', &src[i..]).map_or(n, |p| i + p),
                Tok::Comment,
            ),
            b'/' if src.get(i + 1) == Some(&b'*') => (
                memchr::memmem::find(&src[i + 2..], b"*/").map_or(n, |p| i + 2 + p + 2),
                Tok::Comment,
            ),
            _ => {
                let mut j = i + 1;
                while j < n && !src[j].is_ascii_whitespace() && !b"{}[],:\"/".contains(&src[j]) {
                    j += 1;
                }
                (j, Tok::Value)
            }
        };
        match token {
            Tok::Close => {
                let stray = depth == 0;
                depth = depth.saturating_sub(1);
                w.line(depth, i);
                w.put(i, end);
                // After one closing nothing, whatever follows starts a line.
                fresh = stray;
                after_value = !stray;
                ended = depth == 0 && !stray;
            }
            Tok::Comma => {
                w.put(i, end);
                fresh = true;
                after_value = false;
            }
            Tok::Colon => {
                w.put(i, end);
                w.lit(b" ");
                fresh = false;
                after_value = false;
            }
            Tok::Comment => {
                w.line(depth, i);
                w.put(i, end);
                fresh = true;
            }
            Tok::Open | Tok::Value | Tok::Empty => {
                if fresh {
                    w.line(depth, i);
                } else if after_value {
                    w.lit(b" ");
                }
                w.put(i, end);
                if token == Tok::Open {
                    depth += 1;
                    fresh = true;
                    after_value = false;
                } else {
                    fresh = false;
                    after_value = true;
                    ended = depth == 0;
                }
            }
        }
        i = end;
    }
    Stop::Done
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    Open,
    Close,
    Empty,
    Comma,
    Colon,
    Value,
    Comment,
}

/// One past the closing quote of the string starting at `i`, or the end.
fn string_end(src: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    while let Some(p) = memchr::memchr2(b'"', b'\\', &src[j..]) {
        j += p;
        if src[j] == b'\\' {
            j += 2;
            if j >= src.len() {
                return src.len();
            }
        } else {
            return j + 1;
        }
    }
    src.len()
}

// ---------------------------------------------------------------- XML

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum X {
    /// `<a ...>`
    Start,
    /// `</a>`
    End,
    /// `<a/>`, `<?...?>`, `<!--...-->`, `<![CDATA[...]]>`, `<!DOCTYPE ...>`
    Single,
    Text,
}

/// The XML token at `i`: its kind and where it ends.
fn xml_token(src: &[u8], i: usize) -> (X, usize) {
    let n = src.len();
    let rest = &src[i..];
    let find = |pat: &[u8], from: usize| {
        memchr::memmem::find(&src[i + from..], pat).map_or(n, |p| i + from + p + pat.len())
    };
    if rest[0] != b'<' {
        return (X::Text, text_end(src, i));
    }
    if rest.starts_with(b"<!--") {
        return (X::Single, find(b"-->", 4));
    }
    if rest.starts_with(b"<![CDATA[") {
        return (X::Single, find(b"]]>", 9));
    }
    if rest.starts_with(b"<?") {
        return (X::Single, find(b"?>", 2));
    }
    if rest.starts_with(b"<!") {
        // A DOCTYPE, whose internal subset in [...] holds `>`s.
        let (mut j, mut nest, mut quote) = (i + 2, 0usize, None);
        while j < n {
            let b = src[j];
            match quote {
                Some(q) if b == q => quote = None,
                Some(_) => {}
                None => match b {
                    b'"' | b'\'' => quote = Some(b),
                    b'[' => nest += 1,
                    b']' => nest = nest.saturating_sub(1),
                    b'>' if nest == 0 => return (X::Single, j + 1),
                    _ => {}
                },
            }
            j += 1;
        }
        return (X::Single, n);
    }
    let closing = rest.get(1) == Some(&b'/');
    let named = rest
        .get(usize::from(closing) + 1)
        .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_' || b == b':' || b >= 0x80);
    if !named {
        // A stray `<` in text.
        return (X::Text, text_end(src, i + 1));
    }
    let (mut j, mut quote) = (i + 1, None);
    while j < n {
        let b = src[j];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => {
                let kind = if closing {
                    X::End
                } else if src[j - 1] == b'/' {
                    X::Single
                } else {
                    X::Start
                };
                return (kind, j + 1);
            }
            None => {}
        }
        j += 1;
    }
    (if closing { X::End } else { X::Start }, n)
}

/// Where text starting at `i` ends: at the next `<` that starts markup.
fn text_end(src: &[u8], i: usize) -> usize {
    let mut j = i;
    while let Some(p) = memchr::memchr(b'<', &src[j..]) {
        let at = j + p;
        let next = src.get(at + 1).copied();
        if next.is_some_and(|b| {
            b.is_ascii_alphabetic() || matches!(b, b'_' | b':' | b'/' | b'!' | b'?') || b >= 0x80
        }) {
            return at;
        }
        j = at + 1;
    }
    src.len()
}

/// Most bytes looked ahead from an element's start tag to tell whether
/// its text and elements are mixed (a paragraph with emphasis in it),
/// which is kept as it is.
const LOOK_AHEAD: usize = 16 << 10;

/// For the element whose start tag ends at `from`: where it ends, if it
/// does within `LOOK_AHEAD` bytes and holds both text and elements (or
/// asks for its spaces kept), so it's copied as it is.
fn keep_as_is(src: &[u8], tag: (usize, usize)) -> Option<usize> {
    let preserve = memchr::memmem::find(&src[tag.0..tag.1], b"xml:space").is_some_and(|p| {
        let after = &src[tag.0 + p..tag.1];
        memchr::memmem::find(after, b"preserve").is_some()
    });
    let limit = (tag.1 + LOOK_AHEAD).min(src.len());
    let (mut i, mut depth) = (tag.1, 0usize);
    let (mut text, mut elements) = (false, false);
    while i < limit {
        let (t, end) = xml_token(src, i);
        match t {
            X::Text if depth == 0 && !src[i..end].iter().all(u8::is_ascii_whitespace) => {
                text = true
            }
            X::Text => {}
            X::Start => {
                elements |= depth == 0;
                depth += 1;
            }
            X::Single => elements |= depth == 0,
            X::End if depth == 0 => return ((text && elements) || preserve).then_some(end),
            X::End => depth -= 1,
        }
        i = end;
    }
    None
}

fn xml(w: &mut Writer) -> Stop {
    let src = w.src;
    let n = src.len();
    let mut i = 0;
    let mut depth = 0usize;
    while i < n {
        if let Some(stop) = w.stop() {
            return stop;
        }
        let (t, end) = xml_token(src, i);
        match t {
            X::Text => {
                // Text between elements: only indentation, unless it's
                // all that's there (a damaged file); then trimmed.
                let piece = &src[i..end];
                if let Some(a) = piece.iter().position(|b| !b.is_ascii_whitespace()) {
                    let b = piece
                        .iter()
                        .rposition(|b| !b.is_ascii_whitespace())
                        .unwrap()
                        + 1;
                    w.line(depth, i + a);
                    w.put(i + a, i + b);
                }
            }
            X::Single => {
                w.line(depth, i);
                w.put(i, end);
            }
            X::End => {
                depth = depth.saturating_sub(1);
                w.line(depth, i);
                w.put(i, end);
            }
            X::Start => {
                w.line(depth, i);
                if let Some(e) = keep_as_is(src, (i, end)) {
                    w.put(i, e);
                    i = e;
                    continue;
                }
                w.put(i, end);
                // Only text, or nothing, then the end tag: all on one line.
                let (t2, e2) = if end < n {
                    xml_token(src, end)
                } else {
                    (X::Single, end)
                };
                let close = match t2 {
                    X::End => Some((end, e2)),
                    X::Text if e2 < n => match xml_token(src, e2) {
                        (X::End, e3) => Some((e2, e3)),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((_, e)) = close {
                    w.put(end, e);
                    i = e;
                    continue;
                }
                depth += 1;
            }
        }
        i = end;
    }
    Stop::Done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(kind: Kind, s: &str) -> String {
        let out = run(kind, s.as_bytes(), usize::MAX, &AtomicBool::new(false)).unwrap();
        let text = String::from_utf8(out.text).unwrap();
        assert_eq!(
            out.src.len(),
            text.lines().count().max(usize::from(!text.is_empty())),
            "{text}"
        );
        text
    }

    /// The bytes outside JSON strings, without whitespace, followed by the strings.
    fn essence(s: &str) -> (String, Vec<String>) {
        let b = s.as_bytes();
        let (mut outside, mut strings, mut i) = (String::new(), Vec::new(), 0);
        while i < b.len() {
            if b[i] == b'"' {
                let e = string_end(b, i);
                strings.push(s[i..e].to_string());
                i = e;
            } else {
                if !b[i].is_ascii_whitespace() {
                    outside.push(b[i] as char);
                }
                i += 1;
            }
        }
        (outside, strings)
    }

    #[test]
    fn json_is_indented_and_otherwise_kept() {
        let src = r#"{"name":"lyst","n":[1,2.50e3,-0],"empty":{},"none":[ ],"s":"a{b},c:\"d\"","t":true,"o":{"k":null}}"#;
        let out = fmt(Kind::Json, src);
        assert_eq!(
            out,
            r#"{
  "name": "lyst",
  "n": [
    1,
    2.50e3,
    -0
  ],
  "empty": {},
  "none": [ ],
  "s": "a{b},c:\"d\"",
  "t": true,
  "o": {
    "k": null
  }
}"#
        );
        assert_eq!(essence(&out), essence(src));
    }

    #[test]
    fn json_lines_comments_and_damage() {
        assert_eq!(
            fmt(Kind::Json, "{\"a\":1}\n{\"a\":2}\n"),
            "{\n  \"a\": 1\n}\n\n{\n  \"a\": 2\n}"
        );
        assert_eq!(
            fmt(Kind::Json, "{// note\n\"a\":1/* b */}"),
            "{\n  // note\n  \"a\": 1\n  /* b */\n}"
        );
        // Cut off, and closed too often: laid out all the same.
        assert_eq!(
            fmt(Kind::Json, "{\"a\":[1,{\"b\":\"unterminated"),
            "{\n  \"a\": [\n    1,\n    {\n      \"b\": \"unterminated"
        );
        assert_eq!(fmt(Kind::Json, "]]{\"a\":1 2}"), "]\n]\n{\n  \"a\": 1 2\n}");
        assert_eq!(fmt(Kind::Json, "  \n "), "");
    }

    #[test]
    fn source_offsets_follow_the_lines() {
        let src = "[{\"a\":1},\n{\"b\":\"x\"}]";
        let out = run(
            Kind::Json,
            src.as_bytes(),
            usize::MAX,
            &AtomicBool::new(false),
        )
        .unwrap();
        let text = String::from_utf8(out.text).unwrap();
        for (line, &at) in text.lines().zip(&out.src) {
            let first = line.trim_start().as_bytes()[0];
            assert_eq!(src.as_bytes()[at], first, "{line:?} from {at}");
        }
    }

    #[test]
    fn output_stops_at_the_limit() {
        let src = format!("[{}1]", "1,".repeat(1000));
        let out = run(Kind::Json, src.as_bytes(), 100, &AtomicBool::new(false)).unwrap();
        assert!(out.cut && out.text.len() < 110);
        assert!(
            !run(
                Kind::Json,
                src.as_bytes(),
                usize::MAX,
                &AtomicBool::new(false)
            )
            .unwrap()
            .cut
        );
    }

    #[test]
    fn xml_elements_are_indented_and_text_kept() {
        let src = concat!(
            r#"<?xml version="1.0"?><!DOCTYPE feed [<!ENTITY a "x>y">]><feed a="1>2" b='q'>"#,
            r#"<title>Notes &amp; more</title><empty/><none></none><!-- a comment -->"#,
            r#"<entry><p>Some <b>bold</b> text</p><code xml:space="preserve"><x>  y</x></code>"#,
            r#"<data><![CDATA[<raw> & ]]></data></entry></feed>"#
        );
        assert_eq!(
            fmt(Kind::Xml, src),
            r#"<?xml version="1.0"?>
<!DOCTYPE feed [<!ENTITY a "x>y">]>
<feed a="1>2" b='q'>
  <title>Notes &amp; more</title>
  <empty/>
  <none></none>
  <!-- a comment -->
  <entry>
    <p>Some <b>bold</b> text</p>
    <code xml:space="preserve"><x>  y</x></code>
    <data>
      <![CDATA[<raw> & ]]>
    </data>
  </entry>
</feed>"#
        );
    }

    #[test]
    fn xml_that_is_laid_out_or_damaged() {
        assert_eq!(
            fmt(Kind::Xml, "<a>\n  <b>1</b>\n</a>\n"),
            "<a>\n  <b>1</b>\n</a>"
        );
        assert_eq!(
            fmt(Kind::Xml, "</x></y><a><b>1 < 2</b><c"),
            "</x>\n</y>\n<a>\n  <b>1 < 2</b>\n  <c"
        );
        assert_eq!(
            fmt(Kind::Xml, "<a>text\nover lines</a>"),
            "<a>text\nover lines</a>"
        );
    }

    #[test]
    fn json_and_xml_are_known_by_name_or_content() {
        assert_eq!(kind("a/b.JSON", b""), Some(Kind::Json));
        assert_eq!(kind("x.geojson.gz", b""), Some(Kind::Json));
        assert_eq!(kind("pic.svg", b""), Some(Kind::Xml));
        assert_eq!(kind("data", b"\xEF\xBB\xBF  {\"a\":1}"), Some(Kind::Json));
        assert_eq!(kind("data", b"[{\"a\":1}]"), Some(Kind::Json));
        assert_eq!(kind("data", b"[1, 2]"), Some(Kind::Json));
        assert_eq!(kind("settings.ini", b"[section]\nkey=1"), None);
        assert_eq!(kind("doc", br"{\rtf1\ansi}"), None);
        assert_eq!(
            kind("feed", b"<?xml version=\"1.0\"?><a/>"),
            Some(Kind::Xml)
        );
        assert_eq!(kind("feed", b"<rss version=\"2.0\">"), Some(Kind::Xml));
        assert_eq!(kind("page", b"<!DOCTYPE html><html>"), None);
        assert_eq!(kind("page.html", b"<html><body>"), None);
        assert_eq!(kind("notes.txt", b"plain"), None);
    }

    #[test]
    fn minified_means_long_lines_and_few_breaks() {
        let one_line = format!("{{\"a\":\"{}\"}}", "x".repeat(5000));
        assert!(minified(one_line.as_bytes()));
        assert!(!minified(b"{\"a\":1}"), "short");
        let laid_out = format!(
            "{{\n{}  \"pic\": \"{}\"\n}}\n",
            "  \"k\": 1,\n".repeat(400),
            "x".repeat(2000)
        );
        assert!(!minified(laid_out.as_bytes()));
    }

    #[test]
    fn canceled_work_gives_nothing() {
        let src = format!("[{}1]", "1,".repeat(1 << 20));
        assert!(
            run(
                Kind::Json,
                src.as_bytes(),
                usize::MAX,
                &AtomicBool::new(true)
            )
            .is_none()
        );
    }
}
