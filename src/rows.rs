//! Filtering and sorting a document's lines. The result is a list of the
//! original line numbers to show, in order, and a new document holding just
//! those lines.

use crate::doc::Document;
use crate::search::Search;
use crate::table::Table;
use std::borrow::Cow;
use std::cmp::Ordering;

/// One step applied to the original lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Keep lines matching (or, with `invert`, not matching) the pattern.
    Filter { pattern: String, regex: bool, invert: bool },
    /// Sort table rows by a column (0-based).
    Sort { col: usize, desc: bool },
}

impl Op {
    /// Parses filter input: a leading `!` keeps the lines that don't match.
    pub fn filter(input: &str, regex: bool) -> Result<Op, String> {
        let (invert, pattern) = match input.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, input),
        };
        Search::new(pattern, regex)?;
        Ok(Op::Filter { pattern: pattern.to_string(), regex, invert })
    }

    pub fn is_filter(&self) -> bool {
        matches!(self, Op::Filter { .. })
    }

    /// Short description for the status bar and file info.
    pub fn label(&self) -> String {
        match self {
            Op::Filter { pattern, invert: false, .. } => format!("lines matching \"{pattern}\""),
            Op::Filter { pattern, invert: true, .. } => format!("lines not matching \"{pattern}\""),
            Op::Sort { col, desc } => format!("sorted by column {} {}", col + 1, if *desc { "↓" } else { "↑" }),
        }
    }
}

/// The original line numbers left after applying `ops` in order. A table's
/// header and metadata lines survive filters and stay above sorted rows.
pub fn apply(doc: &Document, table: Option<&Table>, ops: &[Op]) -> Result<Vec<usize>, String> {
    let fixed = |i: usize| table.is_some_and(|t| t.header == Some(i) || t.is_meta(&doc.line(i).1));
    let mut lines: Vec<usize> = (0..doc.line_count()).collect();
    for op in ops {
        match op {
            Op::Filter { pattern, regex, invert } => {
                let s = Search::new(pattern, *regex)?;
                let header = table.and_then(|t| t.header);
                lines.retain(|&i| Some(i) == header || s.is_match(&doc.line(i).1) != *invert);
            }
            Op::Sort { col, desc } => {
                let Some(t) = table else { return Err("Sorting needs table view (D)".into()) };
                let (mut keep, rows): (Vec<usize>, Vec<usize>) = lines.iter().partition(|&&i| fixed(i));
                // Each row's field, found once: finding a line by number
                // scans for it, too slow to do in every comparison.
                let mut keyed: Vec<(usize, Cow<[u8]>)> = rows.iter().map(|&i| (i, field_of(t, doc.line(i).1, *col))).collect();
                keyed.sort_by(|a, b| {
                    let o = compare(&a.1, &b.1);
                    if *desc { o.reverse() } else { o }
                });
                keep.extend(keyed.into_iter().map(|(i, _)| i));
                lines = keep;
            }
        }
    }
    Ok(lines)
}

/// A document of the given original lines, in order.
pub fn build(doc: &Document, lines: &[usize]) -> Document {
    // The lines are found in the order they're in the file, which is
    // quick, whatever order they're wanted in.
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_unstable_by_key(|&k| lines[k]);
    let mut text: Vec<Cow<[u8]>> = vec![Cow::Borrowed(&[]); lines.len()];
    for k in order {
        text[k] = doc.line(lines[k]).1;
    }
    let mut bytes = Vec::with_capacity(text.iter().map(|l| l.len() + 1).sum());
    for l in text {
        bytes.extend_from_slice(&l);
        bytes.push(b'\n');
    }
    Document::from_bytes(doc.name.clone(), bytes).filtered(doc.filter.clone())
}

/// Field `col` of a line, borrowed from the document when the line is.
fn field_of<'a>(t: &Table, line: Cow<'a, [u8]>, col: usize) -> Cow<'a, [u8]> {
    match line {
        Cow::Borrowed(l) => Cow::Borrowed(t.field(l, col)),
        Cow::Owned(l) => Cow::Owned(t.field(&l, col).to_vec()),
    }
}

/// Orders table fields: numbers by value, before text; text naturally
/// (`chr2` before `chr10`), ignoring case; empty fields last.
pub fn compare(a: &[u8], b: &[u8]) -> Ordering {
    let (a, b) = (a.trim_ascii(), b.trim_ascii());
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    let num = |s: &[u8]| std::str::from_utf8(s).ok()?.parse::<f64>().ok().filter(|n| !n.is_nan());
    match (num(a), num(b)) {
        // Rounding to f64 never reverses an order, but can make different
        // numbers equal (9007199254740993 and 9007199254740992): those are
        // settled from their digits.
        (Some(x), Some(y)) => match x.partial_cmp(&y) {
            Some(Ordering::Equal) => match (Decimal::parse(a), Decimal::parse(b)) {
                (Some(p), Some(q)) => p.cmp(&q),
                _ => Ordering::Equal,
            },
            o => o.unwrap_or_else(|| x.total_cmp(&y)),
        },
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => natural(a, b),
    }
}

/// A number in decimal notation, exactly: `0.digits × 10^exp`, with no
/// leading or trailing zeros in `digits` (none at all for zero).
#[derive(PartialEq, Eq)]
struct Decimal {
    negative: bool,
    digits: Vec<u8>,
    exp: i64,
}

impl Decimal {
    /// Parses what `f64` parses, except infinity: `-12.5`, `+.5`, `1e-3`.
    fn parse(s: &[u8]) -> Option<Decimal> {
        let (negative, s) = match s.first() {
            Some(b'-') => (true, &s[1..]),
            Some(b'+') => (false, &s[1..]),
            _ => (false, s),
        };
        let (mantissa, exp) = match s.iter().position(|&c| c == b'e' || c == b'E') {
            Some(i) => (&s[..i], std::str::from_utf8(&s[i + 1..]).ok()?.parse::<i64>().ok()?),
            None => (s, 0),
        };
        let (int, frac) = match mantissa.iter().position(|&c| c == b'.') {
            Some(i) => (&mantissa[..i], &mantissa[i + 1..]),
            None => (mantissa, &[][..]),
        };
        if int.is_empty() && frac.is_empty() || !int.iter().chain(frac).all(u8::is_ascii_digit) {
            return None;
        }
        let all: Vec<u8> = int.iter().chain(frac).copied().collect();
        let lead = all.iter().take_while(|&&c| c == b'0').count();
        let mut digits = all[lead..].to_vec();
        while digits.last() == Some(&b'0') {
            digits.pop();
        }
        if digits.is_empty() {
            return Some(Decimal { negative: false, digits, exp: 0 });
        }
        let exp = exp.checked_add(int.len() as i64 - lead as i64)?;
        Some(Decimal { negative, digits, exp })
    }

    fn cmp_magnitude(&self, other: &Decimal) -> Ordering {
        match (self.digits.is_empty(), other.digits.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            // Digits compare as text: equal exponents line them up.
            _ => self.exp.cmp(&other.exp).then_with(|| self.digits.cmp(&other.digits)),
        }
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Decimal) -> Ordering {
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => self.cmp_magnitude(other),
            (true, true) => other.cmp_magnitude(self),
        }
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Decimal) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Compares runs of digits by value and everything else ignoring case.
fn natural(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let si = i;
            let sj = j;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let (x, y) = (trim_zeros(&a[si..i]), trim_zeros(&b[sj..j]));
            let o = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if o != Ordering::Equal {
                return o;
            }
        } else {
            let o = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            if o != Ordering::Equal {
                return o;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(b))
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|&&c| c == b'0').count().min(d.len().saturating_sub(1));
    &d[n..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::{self, Encoding};
    use crate::table::Format;

    fn table(doc: &Document) -> Table {
        let f = Format::for_name(&doc.name).unwrap();
        Table::new(doc, f, &|b: &[u8], m| encoding::layout(b, Encoding::Utf8, 8, m, false))
    }

    fn texts(doc: &Document, lines: &[usize]) -> Vec<String> {
        lines.iter().map(|&i| String::from_utf8_lossy(&doc.line(i).1).into_owned()).collect()
    }

    #[test]
    fn natural_and_numeric_order() {
        let mut v: Vec<&[u8]> = vec![b"chr10", b"chr2", b"", b"Chr1", b"x", b"10", b"-3.5", b"2", b"chrX", b"007"];
        v.sort_by(|a, b| compare(a, b));
        let v: Vec<_> = v.iter().map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        assert_eq!(v, ["-3.5", "2", "007", "10", "Chr1", "chr2", "chr10", "chrX", "x", ""]);
    }

    #[test]
    fn large_integers_sort_exactly() {
        let big: &[u8] = b"9007199254740993";
        let less: &[u8] = b"9007199254740992";
        assert_eq!(compare(big, less), Ordering::Greater);
        assert_eq!(compare(b"-9007199254740993", b"-9007199254740992"), Ordering::Less);
        // Integers and decimals still mix by value.
        assert_eq!(compare(b"3", b"2.5"), Ordering::Greater);
        assert_eq!(compare(b"+7", b"7"), Ordering::Equal);
        // A decimal between two integers that round to it.
        let mut v: Vec<&[u8]> = vec![b"9007199254740993", b"9007199254740992.0", b"9007199254740992.5", b"9007199254740992"];
        v.sort_by(|a, b| compare(a, b));
        let equal_keep_their_order = [&b"9007199254740992.0"[..], b"9007199254740992"];
        assert_eq!(v[..2], equal_keep_their_order);
        assert_eq!(v[2..], [&b"9007199254740992.5"[..], b"9007199254740993"]);
        // Exponents, zeros and signs.
        assert_eq!(compare(b"1e16", b"10000000000000001"), Ordering::Less);
        assert_eq!(compare(b"1.0e2", b"100"), Ordering::Equal);
        assert_eq!(compare(b"-0", b"0.000"), Ordering::Equal);
        assert_eq!(compare(b"-9007199254740993", b"-9007199254740992.5"), Ordering::Less);
        assert_eq!(compare(b"0.30000000000000001", b"0.3"), Ordering::Greater);
    }

    #[test]
    fn filters_keep_the_header_and_can_invert() {
        let doc = Document::from_bytes("t.csv", b"name,n\nann,3\nbob,10\nanna,2\n".to_vec());
        let t = table(&doc);
        let only = |ops: &[Op]| texts(&doc, &apply(&doc, Some(&t), ops).unwrap());
        assert_eq!(only(&[Op::filter("ann", false).unwrap()]), ["name,n", "ann,3", "anna,2"]);
        assert_eq!(only(&[Op::filter("!ann", false).unwrap()]), ["name,n", "bob,10"]);
        assert!(Op::filter("(", true).is_err());
        // Without a table, nothing is special.
        let plain = Document::from_bytes("log", b"a 1\nb 2\na 3\n".to_vec());
        assert_eq!(texts(&plain, &apply(&plain, None, &[Op::filter("a", false).unwrap()]).unwrap()), ["a 1", "a 3"]);
    }

    #[test]
    fn sorts_rows_below_metadata_and_header() {
        let vcf = b"##fileformat=VCFv4.2\n#CHROM\tPOS\nchr10\t5\nchr2\t30\nchr2\t4\n";
        let doc = Document::from_bytes("v.vcf", vcf.to_vec());
        let t = table(&doc);
        let sorted = |ops: &[Op]| texts(&doc, &apply(&doc, Some(&t), ops).unwrap());
        assert_eq!(
            sorted(&[Op::Sort { col: 0, desc: false }]),
            ["##fileformat=VCFv4.2", "#CHROM\tPOS", "chr2\t30", "chr2\t4", "chr10\t5"],
            "stable: equal keys keep their order"
        );
        assert_eq!(
            sorted(&[Op::Sort { col: 1, desc: true }]),
            ["##fileformat=VCFv4.2", "#CHROM\tPOS", "chr2\t30", "chr10\t5", "chr2\t4"]
        );
        // Filter then sort.
        let ops = [Op::filter("chr2", false).unwrap(), Op::Sort { col: 1, desc: false }];
        assert_eq!(sorted(&ops), ["#CHROM\tPOS", "chr2\t4", "chr2\t30"]);

        let lines = apply(&doc, Some(&t), &ops).unwrap();
        let built = build(&doc, &lines);
        assert_eq!(&*built.all(), b"#CHROM\tPOS\nchr2\t4\nchr2\t30\n");
        assert_eq!(built.name, "v.vcf");
        assert!(apply(&doc, None, &[Op::Sort { col: 0, desc: false }]).is_err());
    }
}
