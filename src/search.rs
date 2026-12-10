//! Text search over document bytes.

use crate::doc::Document;
use regex::bytes::{Regex, RegexBuilder};

pub type Match = (usize, usize);

pub struct Search {
    pub pattern: String,
    re: Regex,
    /// The pattern can match a line break, so a match can span lines.
    spans_lines: bool,
}

impl Search {
    /// Literal by default; `regex` enables regular expressions. Case is
    /// ignored unless the pattern contains an uppercase letter ("smart case").
    pub fn new(pattern: &str, regex: bool) -> Result<Self, String> {
        if pattern.is_empty() {
            return Err("empty pattern".into());
        }
        let src = if regex { pattern.to_string() } else { regex::escape(pattern) };
        let fold = !pattern.chars().any(char::is_uppercase);
        let re = RegexBuilder::new(&src)
            .case_insensitive(fold)
            .multi_line(true)
            .crlf(true)
            .build()
            .map_err(|e| e.to_string())?;
        // Parsed as `regex::bytes` parses it. If that fails somehow, assume
        // the worst: searching across lines is slower but never wrong.
        let spans_lines = regex_syntax::ParserBuilder::new()
            .case_insensitive(fold)
            .multi_line(true)
            .crlf(true)
            .utf8(false)
            .build()
            .parse(&src)
            .map_or(true, |h| matches_newline(&h));
        Ok(Search { pattern: pattern.to_string(), re, spans_lines })
    }

    /// First match starting at or after `from`.
    pub fn forward(&self, data: &[u8], from: usize) -> Option<Match> {
        if from > data.len() {
            return None;
        }
        self.re.find_at(data, from).map(|m| (m.start(), m.end()))
    }

    /// Last match starting strictly before `before`: the one forward search
    /// would find, so a match may span lines as it does going forward.
    pub fn backward(&self, doc: &Document, before: usize) -> Option<Match> {
        if before == 0 {
            return None;
        }
        let first = doc.line_of_offset(before - 1);
        if self.spans_lines {
            return self.backward_spanning(doc, before, doc.line_start(first));
        }
        // Each line is searched in place, so the regex sees what comes before
        // it (`\A`, `\b`) and its line terminator, `\r` included, as it
        // does going forward. The pattern can't match a line break, so no
        // match runs past the end of its line.
        let data = doc.bytes();
        for i in (0..=first).rev() {
            let (start, end) = (doc.line_start(i), doc.line_end(i));
            let (hay, stop) = (&data[..end], before.min(end));
            let mut hit = None;
            let mut at = start;
            while let Some(m) = self.re.find_at(hay, at).filter(|m| m.start() < stop) {
                hit = Some((m.start(), m.end()));
                at = if m.is_empty() { m.end() + 1 } else { m.end() };
                if at > end {
                    break;
                }
            }
            if hit.is_some() {
                return hit;
            }
        }
        None
    }

    /// `backward` for patterns that can match a line break: searches the
    /// whole text from ever earlier line starts, beginning at `from`,
    /// doubling the distance each time.
    fn backward_spanning(&self, doc: &Document, before: usize, mut from: usize) -> Option<Match> {
        let data = doc.bytes();
        let mut step = 64 * 1024;
        loop {
            let mut last = None;
            let mut at = from;
            while let Some(m) = self.re.find_at(data, at).filter(|m| m.start() < before) {
                last = Some((m.start(), m.end()));
                at = if m.is_empty() { m.end() + 1 } else { m.end() };
                if at > data.len() {
                    break;
                }
            }
            if last.is_some() || from == 0 {
                return last;
            }
            from = doc.line_start(doc.line_of_offset(from.saturating_sub(step)));
            step = step.saturating_mul(2);
        }
    }

    pub fn is_match(&self, hay: &[u8]) -> bool {
        self.re.is_match(hay)
    }

    /// Non-empty matches within `hay`, relative to it.
    pub fn matches_in(&self, hay: &[u8]) -> Vec<Match> {
        self.re
            .find_iter(hay)
            .filter(|m| !m.is_empty())
            .take(4096)
            .map(|m| (m.start(), m.end()))
            .collect()
    }
}

/// True if `h` can match a line feed somewhere.
fn matches_newline(h: &regex_syntax::hir::Hir) -> bool {
    use regex_syntax::hir::{Class, HirKind};
    match h.kind() {
        HirKind::Empty | HirKind::Look(_) => false,
        HirKind::Literal(l) => l.0.contains(&b'\n'),
        HirKind::Class(Class::Unicode(c)) => c.ranges().iter().any(|r| r.start() <= '\n' && '\n' <= r.end()),
        HirKind::Class(Class::Bytes(c)) => c.ranges().iter().any(|r| r.start() <= b'\n' && b'\n' <= r.end()),
        HirKind::Repetition(r) => matches_newline(&r.sub),
        HirKind::Capture(c) => matches_newline(&c.sub),
        HirKind::Concat(v) | HirKind::Alternation(v) => v.iter().any(matches_newline),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_case_and_literal() {
        let d = b"Foo foo a.b axb";
        let s = Search::new("foo", false).unwrap();
        assert_eq!(s.forward(d, 0), Some((0, 3)));
        let s = Search::new("foo", false).unwrap();
        assert_eq!(s.forward(d, 1), Some((4, 7)));
        let s = Search::new("Foo", false).unwrap();
        assert_eq!(s.forward(d, 1), None);
        let s = Search::new("a.b", false).unwrap();
        assert_eq!(s.matches_in(d), vec![(8, 11)]);
        let s = Search::new("a.b", true).unwrap();
        assert_eq!(s.matches_in(d).len(), 2);
    }

    #[test]
    fn backward_crosses_lines() {
        let doc = Document::from_bytes("t", b"cat\ndog\ncat dog\nbird\n".to_vec());
        let s = Search::new("cat", false).unwrap();
        assert_eq!(s.backward(&doc, doc.len()), Some((8, 11)));
        assert_eq!(s.backward(&doc, 8), Some((0, 3)));
        assert_eq!(s.backward(&doc, 0), None);
    }

    #[test]
    fn backward_finds_matches_that_span_lines() {
        let doc = Document::from_bytes("t", b"x\nalpha\nbeta\ny\n".to_vec());
        let s = Search::new("alpha\\nbeta", true).unwrap();
        let m = s.forward(doc.bytes(), 0);
        assert_eq!(m, Some((2, 12)));
        assert_eq!(s.backward(&doc, doc.len()), m, "backward finds what forward finds");
        assert_eq!(s.backward(&doc, 3), m, "a match starting before the cursor counts");
        assert_eq!(s.backward(&doc, 2), None);
        // Across many lines, and with \s standing for the line break.
        let mut text = b"a\nb\n".to_vec();
        text.extend(b"filler\n".repeat(20_000));
        let doc = Document::from_bytes("t", text);
        let s = Search::new("a\\sb", true).unwrap();
        assert_eq!(s.backward(&doc, doc.len()), Some((0, 3)));
    }

    #[test]
    fn backward_sees_crlf_and_the_start_of_the_text() {
        let doc = Document::from_bytes("t", b"alpha\r\nbeta\r\n".to_vec());
        let cr = Search::new("a\\r", true).unwrap();
        assert_eq!(cr.backward(&doc, doc.len()), Some((10, 12)));
        assert_eq!(cr.backward(&doc, 10), Some((4, 6)));
        assert_eq!(cr.backward(&doc, 10), cr.forward(doc.bytes(), 0), "backward finds what forward finds");
        let start = Search::new("\\Abeta", true).unwrap();
        assert_eq!(start.forward(doc.bytes(), 0), None);
        assert_eq!(start.backward(&doc, doc.len()), None, "beta isn't at the start of the text");
        let start = Search::new("\\Aalpha", true).unwrap();
        assert_eq!(start.backward(&doc, doc.len()), Some((0, 5)));
        // A word boundary looks at the byte before the line too.
        let doc = Document::from_bytes("t", b"xfoo\nfoo\n".to_vec());
        let word = Search::new("\\bfoo", true).unwrap();
        assert_eq!(word.backward(&doc, 5), None);
        assert_eq!(word.backward(&doc, doc.len()), Some((5, 8)));
    }

    #[test]
    fn which_patterns_can_span_lines() {
        let spans = |p: &str, regex| Search::new(p, regex).unwrap().spans_lines;
        assert!(!spans("foo", false));
        assert!(!spans("a.b", true), ". doesn't match a line break");
        assert!(!spans("^b.*d$", true));
        assert!(!spans("[A-Z]+", true));
        assert!(spans("a\\nb", true));
        assert!(spans("a\\sb", true));
        assert!(spans("[^x]+", true));
        assert!(spans("(?s)a.b", true));
    }

    #[test]
    fn anchors_work_per_line_with_crlf() {
        let s = Search::new("^b.*d$", true).unwrap();
        assert_eq!(s.forward(b"abc\r\nbird\r\n", 0), Some((5, 9)));
    }

    #[test]
    fn bad_patterns_are_errors() {
        assert!(Search::new("", false).is_err());
        assert!(Search::new("(unclosed", true).is_err());
        // The same text is fine as a literal.
        assert!(Search::new("(unclosed", false).is_ok());
    }

    #[test]
    fn forward_at_and_past_the_end() {
        let s = Search::new("x", false).unwrap();
        assert_eq!(s.forward(b"abx", 2), Some((2, 3)));
        assert_eq!(s.forward(b"abx", 3), None);
        assert_eq!(s.forward(b"abx", 99), None);
    }

    #[test]
    fn backward_picks_last_match_before_cursor_on_same_line() {
        let doc = Document::from_bytes("t", b"ab ab ab\n".to_vec());
        let s = Search::new("ab", false).unwrap();
        assert_eq!(s.backward(&doc, 6), Some((3, 5)));
        assert_eq!(s.backward(&doc, 7), Some((6, 8)), "a match starting before the cursor counts");
        assert_eq!(s.backward(&doc, 1), Some((0, 2)));
    }

    #[test]
    fn uppercase_in_regex_class_turns_off_smart_case() {
        let s = Search::new("[A-Z]+", true).unwrap();
        assert_eq!(s.matches_in(b"abc DEF"), vec![(4, 7)]);
    }

    #[test]
    fn empty_regex_matches_are_not_highlighted() {
        let s = Search::new("x*", true).unwrap();
        assert_eq!(s.matches_in(b"axxb"), vec![(1, 3)]);
    }
}
