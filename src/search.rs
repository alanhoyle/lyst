//! Text search over document bytes.

#[cfg(test)]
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
    #[cfg(test)]
    pub fn backward(&self, doc: &Document, before: usize) -> Option<Match> {
        self.backward_steps(doc.bytes(), before, &mut |_| false).unwrap_or(None)
    }

    /// `forward`, looking through about `PIECE` bytes of whole lines at a
    /// time and asking `stop` between pieces, with how far it's got. A
    /// pattern that can match a line break is searched for all at once.
    pub fn forward_steps(&self, data: &[u8], from: usize, stop: &mut dyn FnMut(usize) -> bool) -> Result<Option<Match>, Stopped> {
        self.forward_in(data, from, PIECE, stop)
    }

    fn forward_in(&self, data: &[u8], from: usize, piece: usize, stop: &mut dyn FnMut(usize) -> bool) -> Result<Option<Match>, Stopped> {
        if self.spans_lines || from > data.len() {
            return Ok(self.forward(data, from));
        }
        let mut at = from;
        loop {
            // Each piece ends after a line break. No match spans one, so
            // a match found in the piece is the one the whole text has,
            // except an empty one at its very end, where the text that
            // follows decides (`$`): the next piece looks at that.
            let end = line_end_from(data, at.saturating_add(piece));
            if let Some(m) = self.re.find_at(&data[..end], at).filter(|m| m.start() < end || end == data.len()) {
                return Ok(Some((m.start(), m.end())));
            }
            if end == data.len() {
                return Ok(None);
            }
            at = end;
            if stop(at) {
                return Err(Stopped);
            }
        }
    }

    /// `backward`, a piece at a time like `forward_steps`, asking `stop`
    /// with how far back it's got.
    pub fn backward_steps(&self, data: &[u8], before: usize, stop: &mut dyn FnMut(usize) -> bool) -> Result<Option<Match>, Stopped> {
        self.backward_in(data, before, PIECE, stop)
    }

    fn backward_in(&self, data: &[u8], before: usize, piece: usize, stop: &mut dyn FnMut(usize) -> bool) -> Result<Option<Match>, Stopped> {
        let before = before.min(data.len());
        if before == 0 {
            return Ok(None);
        }
        if self.spans_lines {
            return self.backward_spanning(data, before, stop);
        }
        // Pieces of whole lines, searched in place, so the regex sees what
        // comes before them (`\A`, `\b`) and the line terminator after,
        // `\r` included, as it does going forward. The pattern can't match
        // a line break, so no match runs out of its line.
        let mut end = before;
        loop {
            let start = line_start_at(data, end.saturating_sub(piece));
            let hay = &data[..line_end_from(data, end - 1)];
            let mut hit = None;
            let mut at = start;
            while let Some(m) = self.re.find_at(hay, at).filter(|m| m.start() < end) {
                hit = Some((m.start(), m.end()));
                at = if m.is_empty() { m.end() + 1 } else { m.end() };
                if at > hay.len() {
                    break;
                }
            }
            if hit.is_some() || start == 0 {
                return Ok(hit);
            }
            end = start;
            if stop(end) {
                return Err(Stopped);
            }
        }
    }

    /// `backward` for patterns that can match a line break: searches the
    /// whole text from ever earlier line starts, beginning with the line
    /// `before` is in, doubling the distance each time.
    fn backward_spanning(&self, data: &[u8], before: usize, stop: &mut dyn FnMut(usize) -> bool) -> Result<Option<Match>, Stopped> {
        let mut from = line_start_at(data, before - 1);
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
                return Ok(last);
            }
            from = line_start_at(data, from.saturating_sub(step));
            step = step.saturating_mul(2);
            if stop(from) {
                return Err(Stopped);
            }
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

/// About how many bytes a stepped search looks through between asking
/// whether to stop: some milliseconds' work.
const PIECE: usize = 8 << 20;

/// A search stopped before it was done.
#[derive(Debug, PartialEq, Eq)]
pub struct Stopped;

/// The start of the line byte `off` is in.
fn line_start_at(data: &[u8], off: usize) -> usize {
    memchr::memrchr(b'\n', &data[..off.min(data.len())]).map_or(0, |p| p + 1)
}

/// One past the end of the line byte `off` is in, its line break included.
fn line_end_from(data: &[u8], off: usize) -> usize {
    if off >= data.len() {
        return data.len();
    }
    memchr::memchr(b'\n', &data[off..]).map_or(data.len(), |p| off + p + 1)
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

    /// The last match starting before `before`, found the slow sure way.
    fn last_before(s: &Search, data: &[u8], before: usize) -> Option<Match> {
        let mut last = None;
        let mut at = 0;
        while let Some(m) = s.forward(data, at).filter(|m| m.0 < before) {
            last = Some(m);
            at = if m.0 == m.1 { m.1 + 1 } else { m.1 };
        }
        last
    }

    #[test]
    fn searching_in_pieces_finds_what_searching_whole_does() {
        let data = b"alpha beta\r\n\nbeta\nxalpha\n  alpha\r\nend alpha";
        let patterns = [
            ("alpha", false),
            ("beta", false),
            ("^alpha", true),
            ("alpha$", true),
            ("^$", true),
            ("\\balpha", true),
            ("a\\r", true),
            ("\\Aalpha", true),
            ("x?", true),
            ("a$\\n", true),
            ("beta\\s+beta", true),
            ("missing", false),
        ];
        let never = &mut |_: usize| false;
        for (p, regex) in patterns {
            let s = Search::new(p, regex).unwrap();
            for piece in [1, 3, 7, 1 << 20] {
                for at in 0..=data.len() {
                    assert_eq!(s.forward_in(data, at, piece, never), Ok(s.forward(data, at)), "{p} forward from {at}, pieces of {piece}");
                    assert_eq!(s.backward_in(data, at, piece, never), Ok(last_before(&s, data, at)), "{p} back from {at}, pieces of {piece}");
                }
            }
        }
    }

    #[test]
    fn a_stepped_search_can_be_stopped() {
        let data = b"one\ntwo\nthree\nfour\n";
        let s = Search::new("four", false).unwrap();
        let mut asked = Vec::new();
        assert_eq!(s.forward_in(data, 0, 1, &mut |at| { asked.push(at); at >= 8 }), Err(Stopped));
        assert_eq!(asked, vec![4, 8], "asked at each line's start");
        let s = Search::new("one", false).unwrap();
        assert_eq!(s.backward_in(data, data.len(), 1, &mut |at| at <= 14), Err(Stopped));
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
