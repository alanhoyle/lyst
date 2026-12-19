//! Filtering and sorting a document's lines. The result is a list of the
//! original line numbers to show, in order, and a new document holding just
//! those lines.

use crate::doc::Document;
use crate::search::Search;
use crate::table::Table;
use std::cmp::Ordering;
use std::ops::Range;

/// One step applied to the original lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Keep lines matching (or, with `invert`, not matching) the pattern.
    Filter {
        pattern: String,
        regex: bool,
        invert: bool,
    },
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
        Ok(Op::Filter {
            pattern: pattern.to_string(),
            regex,
            invert,
        })
    }

    pub fn is_filter(&self) -> bool {
        matches!(self, Op::Filter { .. })
    }

    /// Short description for the status bar and file info.
    pub fn label(&self) -> String {
        match self {
            Op::Filter {
                pattern,
                invert: false,
                ..
            } => format!("lines matching \"{pattern}\""),
            Op::Filter {
                pattern,
                invert: true,
                ..
            } => format!("lines not matching \"{pattern}\""),
            Op::Sort { col, desc } => format!(
                "sorted by column {} {}",
                col + 1,
                if *desc { "↓" } else { "↑" }
            ),
        }
    }
}

/// How much filtering and sorting take on.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes of lines a filter may keep: a document of them is made.
    pub kept: usize,
    /// Rows a sort may take: each one's key is held while sorting.
    pub sorted: usize,
}

/// 1 GB of matching lines, and 5 million rows sorted: a few seconds'
/// sorting.
pub const LIMITS: Limits = Limits {
    kept: 1 << 30,
    sorted: 5_000_000,
};

/// Why `apply` gave up.
#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    /// `stop` said to.
    Stopped,
    /// A bad pattern, no table to sort, or more than `Limits` allow.
    Error(String),
}

/// Lines between asking `stop` whether to go on.
const CHECK: usize = 1 << 14;

/// The original line numbers left after applying `ops`: filters first,
/// then sorts, which comes to the same as applying them in order, since a
/// sort keeps equal rows in order. A table's header and metadata lines
/// survive filters and stay above sorted rows. Every line must have been
/// counted. Every few thousand lines `stop` is asked whether to go on, with
/// what's being done ("Filtering", "Sorting"), and how far through how many
/// lines.
pub fn apply(
    doc: &Document,
    table: Option<&Table>,
    ops: &[Op],
    limits: Limits,
    stop: &mut dyn FnMut(&(&'static str, usize, usize)) -> bool,
) -> Result<Vec<usize>, Failed> {
    let n = doc.line_count();
    let header = table.and_then(|t| t.header);
    // None: all lines, without listing them all.
    let mut lines: Option<Vec<usize>> = None;
    for op in ops {
        let Op::Filter {
            pattern,
            regex,
            invert,
        } = op
        else {
            continue;
        };
        let s = Search::new(pattern, *regex).map_err(Failed::Error)?;
        let total = lines.as_ref().map_or(n, Vec::len);
        let (mut kept, mut bytes) = (Vec::new(), 0);
        let mut failed = None;
        let mut each = |k: usize, i: usize, text: &[u8]| {
            if k.is_multiple_of(CHECK) && stop(&("Filtering", k, total)) {
                failed = Some(Failed::Stopped);
                return false;
            }
            if Some(i) == header || s.is_match(text) != *invert {
                bytes += text.len() + 1;
                if bytes > limits.kept {
                    let size = crate::compress::size(limits.kept as u64);
                    failed = Some(Failed::Error(format!(
                        "More than {size} of lines match: filter more narrowly"
                    )));
                    return false;
                }
                kept.push(i);
            }
            true
        };
        match &lines {
            // Every line, in order: read straight through.
            None => doc.each_line(|i, text| each(i, i, text)),
            Some(l) => fetch(doc, l, &mut each),
        }
        if let Some(f) = failed {
            return Err(f);
        }
        lines = Some(kept);
    }
    for op in ops {
        let &Op::Sort { col, desc } = op else {
            continue;
        };
        let Some(t) = table else {
            return Err(Failed::Error("Sorting needs table view (D)".into()));
        };
        let rows = lines.as_ref().map_or(n, Vec::len);
        if rows > limits.sorted {
            return Err(Failed::Error(format!(
                "{rows} lines are too many to sort (at most {}): & filters them first",
                limits.sorted
            )));
        }
        let all = lines.take().unwrap_or_else(|| (0..n).collect());
        // Each row's field, found once: finding a line by number scans for
        // it, too slow to do in every comparison.
        let mut keep = Vec::new();
        let mut keyed: Vec<(usize, Vec<u8>)> = Vec::with_capacity(all.len());
        let mut stopped = false;
        fetch(doc, &all, |k, i, text| {
            if k.is_multiple_of(CHECK) && stop(&("Sorting", k, all.len())) {
                stopped = true;
                return false;
            }
            if Some(i) == header || t.is_meta(text) {
                keep.push(i);
            } else {
                keyed.push((i, t.field(text, col).to_vec()));
            }
            true
        });
        if stopped {
            return Err(Failed::Stopped);
        }
        keyed.sort_by(|a, b| {
            let o = compare(&a.1, &b.1);
            if desc { o.reverse() } else { o }
        });
        keep.extend(keyed.into_iter().map(|(i, _)| i));
        lines = Some(keep);
    }
    Ok(lines.unwrap_or_else(|| (0..n).collect()))
}

/// A document of the given original lines, in order.
pub fn build(doc: &Document, lines: &[usize]) -> Document {
    // The lines are found in the order they're in the file, which is
    // quick, whatever order they're wanted in.
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_unstable_by_key(|&k| lines[k]);
    let in_file_order: Vec<usize> = order.iter().map(|&k| lines[k]).collect();
    let mut text: Vec<Range<usize>> = vec![0..0; lines.len()];
    let mut found = Vec::new();
    fetch(doc, &in_file_order, |k, _, line| {
        text[order[k]] = found.len()..found.len() + line.len();
        found.extend_from_slice(line);
        true
    });
    let mut bytes = Vec::with_capacity(found.len() + lines.len());
    for r in text {
        bytes.extend_from_slice(&found[r]);
        bytes.push(b'\n');
    }
    Document::from_bytes(doc.name.clone(), bytes).filtered(doc.filter.clone())
}

/// Hands `f` the lines numbered in `wanted`, which must be in order: where
/// in `wanted` each is, its number and its text, until `f` says to stop
/// (false). When they're a good share of the lines, it reads straight
/// through the document, which is much quicker than finding each (a bgzip
/// file's lines are copied out of its blocks one by one otherwise).
fn fetch(doc: &Document, wanted: &[usize], mut f: impl FnMut(usize, usize, &[u8]) -> bool) {
    if wanted.len().saturating_mul(256) < doc.line_count() {
        for (k, &i) in wanted.iter().enumerate() {
            if !f(k, i, &doc.line(i).1) {
                return;
            }
        }
        return;
    }
    let mut k = 0;
    doc.each_line(|i, text| {
        if wanted.get(k) != Some(&i) {
            return k < wanted.len();
        }
        if !f(k, i, text) {
            return false;
        }
        k += 1;
        k < wanted.len()
    });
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
    let num = |s: &[u8]| {
        std::str::from_utf8(s)
            .ok()?
            .parse::<f64>()
            .ok()
            .filter(|n| !n.is_nan())
    };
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
            Some(i) => (
                &s[..i],
                std::str::from_utf8(&s[i + 1..]).ok()?.parse::<i64>().ok()?,
            ),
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
            return Some(Decimal {
                negative: false,
                digits,
                exp: 0,
            });
        }
        let exp = exp.checked_add(int.len() as i64 - lead as i64)?;
        Some(Decimal {
            negative,
            digits,
            exp,
        })
    }

    fn cmp_magnitude(&self, other: &Decimal) -> Ordering {
        match (self.digits.is_empty(), other.digits.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            // Digits compare as text: equal exponents line them up.
            _ => self
                .exp
                .cmp(&other.exp)
                .then_with(|| self.digits.cmp(&other.digits)),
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
    let n = d
        .iter()
        .take_while(|&&c| c == b'0')
        .count()
        .min(d.len().saturating_sub(1));
    &d[n..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::{self, Encoding};
    use crate::table::Format;

    fn table(doc: &Document) -> Table {
        let f = Format::for_name(&doc.name).unwrap();
        Table::new(doc, f, &|b: &[u8], m| {
            encoding::layout(b, Encoding::Utf8, 8, m, false)
        })
    }

    /// `apply` with the usual limits, never stopped.
    fn run(doc: &Document, table: Option<&Table>, ops: &[Op]) -> Result<Vec<usize>, Failed> {
        apply(doc, table, ops, LIMITS, &mut |_| false)
    }

    fn texts(doc: &Document, lines: &[usize]) -> Vec<String> {
        lines
            .iter()
            .map(|&i| String::from_utf8_lossy(&doc.line(i).1).into_owned())
            .collect()
    }

    #[test]
    fn natural_and_numeric_order() {
        let mut v: Vec<&[u8]> = vec![
            b"chr10", b"chr2", b"", b"Chr1", b"x", b"10", b"-3.5", b"2", b"chrX", b"007",
        ];
        v.sort_by(|a, b| compare(a, b));
        let v: Vec<_> = v
            .iter()
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        assert_eq!(
            v,
            [
                "-3.5", "2", "007", "10", "Chr1", "chr2", "chr10", "chrX", "x", ""
            ]
        );
    }

    #[test]
    fn large_integers_sort_exactly() {
        let big: &[u8] = b"9007199254740993";
        let less: &[u8] = b"9007199254740992";
        assert_eq!(compare(big, less), Ordering::Greater);
        assert_eq!(
            compare(b"-9007199254740993", b"-9007199254740992"),
            Ordering::Less
        );
        // Integers and decimals still mix by value.
        assert_eq!(compare(b"3", b"2.5"), Ordering::Greater);
        assert_eq!(compare(b"+7", b"7"), Ordering::Equal);
        // A decimal between two integers that round to it.
        let mut v: Vec<&[u8]> = vec![
            b"9007199254740993",
            b"9007199254740992.0",
            b"9007199254740992.5",
            b"9007199254740992",
        ];
        v.sort_by(|a, b| compare(a, b));
        let equal_keep_their_order = [&b"9007199254740992.0"[..], b"9007199254740992"];
        assert_eq!(v[..2], equal_keep_their_order);
        assert_eq!(v[2..], [&b"9007199254740992.5"[..], b"9007199254740993"]);
        // Exponents, zeros and signs.
        assert_eq!(compare(b"1e16", b"10000000000000001"), Ordering::Less);
        assert_eq!(compare(b"1.0e2", b"100"), Ordering::Equal);
        assert_eq!(compare(b"-0", b"0.000"), Ordering::Equal);
        assert_eq!(
            compare(b"-9007199254740993", b"-9007199254740992.5"),
            Ordering::Less
        );
        assert_eq!(compare(b"0.30000000000000001", b"0.3"), Ordering::Greater);
    }

    #[test]
    fn filters_keep_the_header_and_can_invert() {
        let doc = Document::from_bytes("t.csv", b"name,n\nann,3\nbob,10\nanna,2\n".to_vec());
        let t = table(&doc);
        let only = |ops: &[Op]| texts(&doc, &run(&doc, Some(&t), ops).unwrap());
        assert_eq!(
            only(&[Op::filter("ann", false).unwrap()]),
            ["name,n", "ann,3", "anna,2"]
        );
        assert_eq!(
            only(&[Op::filter("!ann", false).unwrap()]),
            ["name,n", "bob,10"]
        );
        assert!(Op::filter("(", true).is_err());
        // Without a table, nothing is special.
        let plain = Document::from_bytes("log", b"a 1\nb 2\na 3\n".to_vec());
        assert_eq!(
            texts(
                &plain,
                &run(&plain, None, &[Op::filter("a", false).unwrap()]).unwrap()
            ),
            ["a 1", "a 3"]
        );
    }

    #[test]
    fn sorts_rows_below_metadata_and_header() {
        let vcf = b"##fileformat=VCFv4.2\n#CHROM\tPOS\nchr10\t5\nchr2\t30\nchr2\t4\n";
        let doc = Document::from_bytes("v.vcf", vcf.to_vec());
        let t = table(&doc);
        let sorted = |ops: &[Op]| texts(&doc, &run(&doc, Some(&t), ops).unwrap());
        assert_eq!(
            sorted(&[Op::Sort {
                col: 0,
                desc: false
            }]),
            [
                "##fileformat=VCFv4.2",
                "#CHROM\tPOS",
                "chr2\t30",
                "chr2\t4",
                "chr10\t5"
            ],
            "stable: equal keys keep their order"
        );
        assert_eq!(
            sorted(&[Op::Sort { col: 1, desc: true }]),
            [
                "##fileformat=VCFv4.2",
                "#CHROM\tPOS",
                "chr2\t30",
                "chr10\t5",
                "chr2\t4"
            ]
        );
        // Filter then sort.
        let ops = [
            Op::filter("chr2", false).unwrap(),
            Op::Sort {
                col: 1,
                desc: false,
            },
        ];
        assert_eq!(sorted(&ops), ["#CHROM\tPOS", "chr2\t4", "chr2\t30"]);

        let lines = run(&doc, Some(&t), &ops).unwrap();
        let built = build(&doc, &lines);
        assert_eq!(&*built.all(), b"#CHROM\tPOS\nchr2\t4\nchr2\t30\n");
        assert_eq!(built.name, "v.vcf");
        assert!(
            run(
                &doc,
                None,
                &[Op::Sort {
                    col: 0,
                    desc: false
                }]
            )
            .is_err()
        );

        // A sort before a filter comes to the same.
        let ops = [
            Op::Sort {
                col: 1,
                desc: false,
            },
            Op::filter("chr2", false).unwrap(),
        ];
        assert_eq!(sorted(&ops), ["#CHROM\tPOS", "chr2\t4", "chr2\t30"]);
    }

    #[test]
    fn few_lines_are_found_one_by_one_and_many_read_through() {
        let text: String = (0..10_000).map(|i| format!("row{i}\r\n")).collect();
        let doc = Document::from_bytes("log", text.into_bytes());
        let few = [3, 4000, 9999];
        let many: Vec<usize> = (0..10_000).step_by(3).collect();
        for wanted in [&few[..], &many] {
            let mut got = Vec::new();
            fetch(&doc, wanted, |k, i, t| {
                got.push((k, i, t.to_vec()));
                true
            });
            let expect: Vec<_> = wanted
                .iter()
                .enumerate()
                .map(|(k, &i)| (k, i, format!("row{i}").into_bytes()))
                .collect();
            assert_eq!(got, expect);
            let built = build(&doc, &wanted.iter().rev().copied().collect::<Vec<_>>());
            assert_eq!(built.line_count(), wanted.len());
            assert_eq!(
                &*built.line(0).1,
                format!("row{}", wanted[wanted.len() - 1]).as_bytes()
            );
        }
        // A second filter looks only at the lines the first kept.
        let ops = [
            Op::filter("row1", false).unwrap(),
            Op::filter("99", false).unwrap(),
        ];
        assert_eq!(
            texts(&doc, &run(&doc, None, &ops).unwrap()),
            [
                "row199", "row1099", "row1199", "row1299", "row1399", "row1499", "row1599",
                "row1699", "row1799", "row1899", "row1990", "row1991", "row1992", "row1993",
                "row1994", "row1995", "row1996", "row1997", "row1998", "row1999"
            ]
        );
    }

    #[test]
    fn filtering_and_sorting_have_limits_and_can_be_stopped() {
        let text: String = (0..100_000)
            .map(|i| format!("row{i},{}\n", i % 7))
            .collect();
        let doc = Document::from_bytes("t.csv", format!("name,n\n{text}").into_bytes());
        let t = table(&doc);
        let keep_all = Op::filter("row", false).unwrap();
        let sort = Op::Sort {
            col: 1,
            desc: false,
        };
        let small = Limits {
            kept: 1000,
            sorted: 50,
        };
        let failed = |ops: &[Op], limits| match apply(&doc, Some(&t), ops, limits, &mut |_| false) {
            Err(Failed::Error(e)) => e,
            other => panic!("{other:?}"),
        };
        assert!(failed(std::slice::from_ref(&keep_all), small).contains("filter more narrowly"));
        assert!(failed(std::slice::from_ref(&sort), small).contains("100001 lines are too many"));
        // Few enough rows once filtered: the sort is after the filter.
        let few = Op::filter("row1,", false).unwrap();
        assert_eq!(
            apply(&doc, Some(&t), &[sort.clone(), few], small, &mut |_| false)
                .unwrap()
                .len(),
            2
        );

        // Stopped part way, having been told how far it got.
        let mut asked = Vec::new();
        let stopped = apply(&doc, Some(&t), &[keep_all, sort], LIMITS, &mut |&(
            what,
            done,
            total,
        )| {
            asked.push((what, done, total));
            what == "Sorting" && done > 0
        });
        assert_eq!(stopped, Err(Failed::Stopped));
        assert_eq!(asked.first(), Some(&("Filtering", 0, 100_001)));
        assert_eq!(asked.last(), Some(&("Sorting", CHECK, 100_001)));
    }
}
