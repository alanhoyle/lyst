//! RTF documents shown as their text, and what their `\info` group says
//! (title, author, dates) for the info page.
//!
//! The text is what a word processor would show: paragraphs as lines, tabs
//! and table cells as tabs, characters decoded from the document's code
//! page (or its font's, for East Asian and other scripts) and `\u`
//! escapes. Font, style and color tables, pictures, embedded objects,
//! field instructions and other destinations that aren't text are left
//! out. It reads byte by byte with an explicit stack, so deep nesting or a
//! damaged file can't overflow anything: what can't be understood is
//! skipped, and a file cut short shows what came before.

use encoding_rs::Encoding;

/// Whether a file's first bytes are RTF's.
pub fn is_rtf(head: &[u8]) -> bool {
    head.starts_with(b"{\\rtf")
}

/// An RTF document's text, and what its `\info` group says.
pub struct Rtf {
    pub text: String,
    /// Labeled, in the order the info page shows them.
    pub info: Vec<(&'static str, String)>,
}

/// What a group's text is for.
#[derive(Clone, Copy, PartialEq)]
enum Dest {
    /// The document's text.
    Body,
    /// Left out: a table, picture, instruction or unknown destination.
    Skip,
    /// The font table: font numbers and their character sets.
    Fonts,
    /// The `\info` group, and the field of it being read.
    Info,
    Field(usize),
    /// A date in `\info`: creation or revision.
    Date(usize),
}

/// The `\info` fields kept, by control word, and their labels.
const FIELDS: [(&str, &str); 9] = [
    ("title", "Title"),
    ("subject", "Subject"),
    ("author", "Author"),
    ("manager", "Manager"),
    ("company", "Company"),
    ("category", "Category"),
    ("keywords", "Keywords"),
    ("doccomm", "Comment"),
    ("operator", "Last saved by"),
];

const DATES: [(&str, &str); 2] = [("creatim", "Created"), ("revtim", "Revised")];

/// Destinations whose text isn't the document's.
const SKIPPED: &[&str] = &[
    "colortbl",
    "stylesheet",
    "listtable",
    "listoverridetable",
    "revtbl",
    "rsidtbl",
    "generator",
    "pict",
    "nonshppict",
    "objdata",
    "objclass",
    "fldinst",
    "themedata",
    "colorschememapping",
    "datastore",
    "latentstyles",
    "xmlnstbl",
    "header",
    "headerl",
    "headerr",
    "headerf",
    "footer",
    "footerl",
    "footerr",
    "footerf",
    "footnote",
    "annotation",
    "atnid",
    "atnauthor",
    "shpinst",
    "pntxta",
    "pntxtb",
    "bkmkstart",
    "bkmkend",
    "falt",
    "panose",
    "pgdsctbl",
    "mmathPr",
    "filetbl",
    "protusertbl",
    "userprops",
    "template",
    "wgrffmtfilter",
];

#[derive(Clone, Copy)]
struct State {
    dest: Dest,
    /// Characters after a `\u` escape that stand in for it, to skip.
    uc: usize,
    /// The code page text is in here: the document's, or its font's.
    cp: u32,
}

/// Converts RTF to text, reading at most `max` bytes of text out.
pub fn convert(src: &[u8], max: usize) -> Rtf {
    let mut c = Converter {
        src,
        i: 0,
        doc_cp: 1252,
        state: State {
            dest: Dest::Body,
            uc: 1,
            cp: 1252,
        },
        stack: Vec::new(),
        fonts: Vec::new(),
        font: None,
        pending: Vec::new(),
        skip: 0,
        star: false,
        text: String::new(),
        fields: vec![String::new(); FIELDS.len()],
        dates: [[0; 5]; DATES.len()],
        max,
    };
    c.run();
    let mut info = Vec::new();
    for (k, (_, label)) in FIELDS.iter().enumerate() {
        let v = c.fields[k].split_whitespace().collect::<Vec<_>>().join(" ");
        if !v.is_empty() {
            info.push((*label, v));
        }
    }
    for (k, (_, label)) in DATES.iter().enumerate() {
        let [y, mo, d, h, mi] = c.dates[k];
        if y > 0 {
            info.push((*label, format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")));
        }
    }
    Rtf { text: c.text, info }
}

struct Converter<'a> {
    src: &'a [u8],
    i: usize,
    /// The document's code page (`\ansicpg`), for fonts that don't say.
    doc_cp: u32,
    state: State,
    stack: Vec<State>,
    /// Font numbers and their code pages, from the font table.
    fonts: Vec<(i32, u32)>,
    /// The font being defined in the font table.
    font: Option<i32>,
    /// Text bytes not yet decoded: a multi-byte character can come as
    /// several `\'` escapes.
    pending: Vec<u8>,
    /// Characters still to skip after a `\u` escape.
    skip: usize,
    /// The group just opened started with `\*`: unknown, it's skipped.
    star: bool,
    text: String,
    fields: Vec<String>,
    dates: [[i32; 5]; 2],
    max: usize,
}

impl Converter<'_> {
    fn run(&mut self) {
        while self.i < self.src.len() && self.text.len() < self.max {
            let b = self.src[self.i];
            self.i += 1;
            match b {
                b'{' => {
                    self.flush();
                    self.stack.push(self.state);
                    self.star = false;
                }
                b'}' => {
                    self.flush();
                    if let Some(s) = self.stack.pop() {
                        self.state = s;
                    }
                    self.star = false;
                }
                b'\\' => self.control(),
                b'\r' | b'\n' => {}
                _ => self.byte(b),
            }
        }
        self.flush();
    }

    /// A character of text, as a byte in the current code page.
    fn byte(&mut self, b: u8) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if matches!(self.state.dest, Dest::Body | Dest::Field(_)) {
            self.pending.push(b);
        }
    }

    /// Text decoded from Unicode, already a character.
    fn push(&mut self, s: &str) {
        self.flush();
        match self.state.dest {
            Dest::Body => self.text.push_str(s),
            Dest::Field(k) => self.fields[k].push_str(s),
            _ => {}
        }
    }

    /// Decodes the pending bytes in the current code page.
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.pending);
        let s = decode(&bytes, self.state.cp);
        match self.state.dest {
            Dest::Body => self.text.push_str(&s),
            Dest::Field(k) => self.fields[k].push_str(&s),
            _ => {}
        }
    }

    fn control(&mut self) {
        let Some(&c) = self.src.get(self.i) else {
            return;
        };
        if !c.is_ascii_alphabetic() {
            self.i += 1;
            return self.symbol(c);
        }
        let start = self.i;
        while self.src.get(self.i).is_some_and(u8::is_ascii_alphabetic) {
            self.i += 1;
        }
        let word = std::str::from_utf8(&self.src[start..self.i]).unwrap_or("");
        let num_start = self.i;
        if self.src.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        while self.src.get(self.i).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
        let param: Option<i32> = std::str::from_utf8(&self.src[num_start..self.i])
            .ok()
            .and_then(|n| n.parse().ok());
        // A space ends a control word, and is part of it.
        if self.src.get(self.i) == Some(&b' ') {
            self.i += 1;
        }
        self.word(word, param);
    }

    fn symbol(&mut self, c: u8) {
        match c {
            b'\'' => {
                let hex = self
                    .src
                    .get(self.i..self.i + 2)
                    .and_then(|h| std::str::from_utf8(h).ok());
                if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    self.i += 2;
                    self.byte(b);
                }
            }
            b'\\' | b'{' | b'}' => self.byte(c),
            b'*' => self.star = true,
            b'~' => self.text_char("\u{a0}"),
            b'_' => self.text_char("\u{2011}"),
            // A line break escaped in the file: a paragraph, as \par.
            b'\n' | b'\r' => self.text_char("\n"),
            // Soft hyphens, index entries, formulas: nothing shown.
            _ => {}
        }
    }

    /// A character that counts as one of those a `\u` escape's stand-in
    /// skips.
    fn text_char(&mut self, s: &str) {
        if self.skip > 0 {
            self.skip -= 1;
        } else {
            self.push(s);
        }
    }

    fn word(&mut self, word: &str, param: Option<i32>) {
        // \bin's bytes are data, whatever the destination.
        if word == "bin" {
            self.i = self
                .i
                .saturating_add(param.unwrap_or(0).max(0) as usize)
                .min(self.src.len());
            return;
        }
        let star = std::mem::take(&mut self.star);
        if self.state.dest == Dest::Skip {
            return;
        }
        // A destination starts a group: what's in it isn't text, or is the
        // info's.
        if SKIPPED.contains(&word) {
            self.flush();
            self.state.dest = Dest::Skip;
            return;
        }
        match self.state.dest {
            Dest::Fonts => return self.font_word(word, param),
            Dest::Info | Dest::Field(_) | Dest::Date(_) => return self.info_word(word, param),
            _ => {}
        }
        match word {
            "fonttbl" => {
                self.flush();
                self.state.dest = Dest::Fonts;
            }
            "info" => {
                self.flush();
                self.state.dest = Dest::Info;
            }
            "ansicpg" => {
                self.doc_cp = param.unwrap_or(1252).max(0) as u32;
                self.state.cp = self.doc_cp;
            }
            "mac" => self.set_doc_cp(10000),
            "pc" => self.set_doc_cp(437),
            "pca" => self.set_doc_cp(850),
            "f" => {
                self.flush();
                let f = param.unwrap_or(0);
                self.state.cp = self
                    .fonts
                    .iter()
                    .find(|(n, _)| *n == f)
                    .map_or(self.doc_cp, |&(_, cp)| cp);
            }
            "uc" => self.state.uc = param.unwrap_or(1).max(0) as usize,
            "u" => {
                let mut n = param.unwrap_or(0);
                if n < 0 {
                    n += 65536;
                }
                let c = char::from_u32(n as u32).unwrap_or('\u{fffd}');
                self.push(c.encode_utf8(&mut [0; 4]));
                self.skip = self.state.uc;
            }
            "row" => {
                // Each cell ends with a tab, the last one too: the row's end
                // takes its place.
                self.flush();
                if self.state.dest == Dest::Body && self.text.ends_with('\t') {
                    self.text.pop();
                }
                self.text_char("\n");
            }
            "par" | "line" | "sect" | "page" | "lbr" => self.text_char("\n"),
            "tab" | "cell" | "nestcell" => self.text_char("\t"),
            "emdash" => self.text_char("—"),
            "endash" => self.text_char("–"),
            "lquote" => self.text_char("‘"),
            "rquote" => self.text_char("’"),
            "ldblquote" => self.text_char("“"),
            "rdblquote" => self.text_char("”"),
            "bullet" => self.text_char("•"),
            "emspace" | "enspace" | "qmspace" => self.text_char(" "),
            "zwj" | "zwnj" | "ltrmark" | "rtlmark" => {}
            // Unknown, after \*: a destination this reader doesn't know.
            _ if star => {
                self.flush();
                self.state.dest = Dest::Skip;
            }
            _ => {}
        }
    }

    fn set_doc_cp(&mut self, cp: u32) {
        self.doc_cp = cp;
        self.state.cp = cp;
    }

    fn font_word(&mut self, word: &str, param: Option<i32>) {
        match word {
            "f" => {
                let f = param.unwrap_or(0);
                self.font = Some(f);
                self.fonts.push((f, self.doc_cp));
            }
            "fcharset" | "cpg" => {
                let cp = if word == "cpg" {
                    param.map(|p| p.max(0) as u32)
                } else {
                    charset_cp(param.unwrap_or(0))
                };
                if let (Some(f), Some(cp)) = (self.font, cp)
                    && let Some(e) = self.fonts.iter_mut().rev().find(|(n, _)| *n == f)
                {
                    e.1 = cp;
                }
            }
            _ => {}
        }
    }

    fn info_word(&mut self, word: &str, param: Option<i32>) {
        if let Some(k) = FIELDS.iter().position(|(w, _)| *w == word) {
            self.flush();
            self.state.dest = Dest::Field(k);
        } else if let Some(k) = DATES.iter().position(|(w, _)| *w == word) {
            self.state.dest = Dest::Date(k);
        } else if let Dest::Date(k) = self.state.dest
            && let Some(p) = ["yr", "mo", "dy", "hr", "min"]
                .iter()
                .position(|w| *w == word)
        {
            self.dates[k][p] = param.unwrap_or(0);
        } else if matches!(self.state.dest, Dest::Field(_)) {
            match word {
                "u" => {
                    let n = param.unwrap_or(0);
                    let c = char::from_u32(if n < 0 { n + 65536 } else { n } as u32)
                        .unwrap_or('\u{fffd}');
                    self.push(c.encode_utf8(&mut [0; 4]));
                    self.skip = self.state.uc;
                }
                "uc" => self.state.uc = param.unwrap_or(1).max(0) as usize,
                _ => {}
            }
        }
    }
}

/// The code page of a font's `\fcharset`.
fn charset_cp(charset: i32) -> Option<u32> {
    Some(match charset {
        0 => 1252,
        77 => 10000,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        254 => 437,
        255 => 850,
        // Default, symbol and OEM fonts: the document's code page.
        _ => return None,
    })
}

/// Bytes in code page `cp` as text.
fn decode(bytes: &[u8], cp: u32) -> String {
    if cp == 437 {
        return bytes
            .iter()
            .map(|&b| {
                if b < 0x80 {
                    b as char
                } else {
                    crate::encoding::cp437(b)
                }
            })
            .collect();
    }
    let enc: &'static Encoding = match cp {
        65001 => encoding_rs::UTF_8,
        10000 => encoding_rs::MACINTOSH,
        932 => encoding_rs::SHIFT_JIS,
        936 => encoding_rs::GBK,
        949 => encoding_rs::EUC_KR,
        950 => encoding_rs::BIG5,
        866 => encoding_rs::IBM866,
        874 => encoding_rs::WINDOWS_874,
        1250 => encoding_rs::WINDOWS_1250,
        1251 => encoding_rs::WINDOWS_1251,
        1253 => encoding_rs::WINDOWS_1253,
        1254 => encoding_rs::WINDOWS_1254,
        1255 => encoding_rs::WINDOWS_1255,
        1256 => encoding_rs::WINDOWS_1256,
        1257 => encoding_rs::WINDOWS_1257,
        1258 => encoding_rs::WINDOWS_1258,
        _ => encoding_rs::WINDOWS_1252,
    };
    enc.decode_without_bom_handling(bytes).0.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(rtf: &str) -> String {
        convert(rtf.as_bytes(), usize::MAX).text
    }

    #[test]
    fn paragraphs_tabs_and_special_characters() {
        let rtf = r"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0\fswiss Helvetica;}}{\colortbl;\red255\green0\blue0;}
\pard\f0 First {\b bold} line.\par
Caf\'e9 \'97 \'93quoted\'94\tab next\line
\emdash\~\ldblquote x\rdblquote\par
\\ \{ \}\
done}";
        assert_eq!(
            text(rtf),
            "First bold line.\nCafé — “quoted”\tnext\n—\u{a0}“x”\n\\ { }\ndone"
        );
    }

    #[test]
    fn table_rows_are_lines_of_tab_separated_cells() {
        let rtf = r"{\rtf1\trowd\cellx100\cellx200 a\cell b\cell\row\trowd 1\cell 2\cell\row}";
        assert_eq!(text(rtf), "a\tb\n1\t2\n");
    }

    #[test]
    fn unicode_escapes_skip_their_stand_ins() {
        // Word writes each character twice: as \u, then as a stand-in.
        assert_eq!(text(r"{\rtf1\uc1 a\u8212\'97b\u8220?c}"), "a—b“c");
        assert_eq!(text(r"{\rtf1\uc2 a\u26085\'93\'fab}"), "a日b");
        assert_eq!(text(r"{\rtf1\uc0\u26085 \u26412 x}"), "日本x");
        assert_eq!(text(r"{\rtf1 \u-4064?}"), "\u{f020}");
    }

    #[test]
    fn code_pages_from_the_document_or_the_font() {
        assert_eq!(
            text(r"{\rtf1\ansi\ansicpg1251 \'cf\'f0\'e8\'e2\'e5\'f2}"),
            "Привет"
        );
        // A Japanese font in a Western document: its bytes are Shift-JIS,
        // a character in two escapes.
        let rtf = r"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Arial;}{\f1\fcharset128 MS Gothic;}}\f0 A \f1\'93\'fa\'96\'7b\f0  \'e9}";
        assert_eq!(text(rtf), "A 日本 é");
        assert_eq!(text(r"{\rtf1\mac \'8e}"), "é");
    }

    #[test]
    fn what_isnt_text_is_left_out() {
        let rtf = r"{\rtf1{\stylesheet{\s0 Normal;}}{\*\generator Riched20;}{\info{\title T}}
Before {\pict\pngblip 89504e47} {\*\unknownthing hidden} {\field{\*\fldinst HYPERLINK x}{\fldrslt link}} {\*\objdata \bin4 }}{}} after.}";
        assert_eq!(text(rtf), "Before   link  after.");
    }

    #[test]
    fn info_gives_title_author_and_dates() {
        let rtf = r"{\rtf1{\info{\title The  Title}{\author Ann \u233?}{\company Co}{\creatim\yr2024\mo3\dy5\hr9\min7}{\revtim\yr2025\mo1\dy2}}Body}";
        let r = convert(rtf.as_bytes(), usize::MAX);
        assert_eq!(r.text, "Body");
        assert_eq!(
            r.info,
            [
                ("Title", "The Title".to_string()),
                ("Author", "Ann é".into()),
                ("Company", "Co".into()),
                ("Created", "2024-03-05 09:07".into()),
                ("Revised", "2025-01-02 00:00".into())
            ]
        );
    }

    #[test]
    fn damaged_and_deep_documents_still_read() {
        assert_eq!(text(r"{\rtf1 cut {\b short"), "cut short");
        assert_eq!(text(r"{\rtf1 extra}} braces}"), "extra braces");
        let deep = format!("{{\\rtf1 {}x{}}}", "{".repeat(100_000), "}".repeat(100_000));
        assert_eq!(text(&deep), "x");
        assert_eq!(text(r"{\rtf1 ends with \"), "ends with ");
        assert_eq!(text(r"{\rtf1 bad \'zz hex \bin99999 }"), "bad zz hex ");
        // Text stops at the limit.
        assert_eq!(convert(br"{\rtf1 abcdef\par ghi}", 3).text.len(), 7);
    }
}
