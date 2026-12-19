//! Table view for delimited text: CSV, TSV, and tab-separated
//! bioinformatics formats (VCF, BED, GTF/GFF, SAM, PAF, ...).
//!
//! Each line is one row. CSV quoting is understood within a line, but a
//! quoted field containing a line break ends the row at the break.

use crate::doc::Document;
use crate::encoding::{Cell, CellKind};
use memchr::memchr;

/// Widest a column grows before its fields are cut off with `…`.
pub const MAX_WIDTH: usize = 40;
/// Widest the last column of an archive listing (the entry name) grows.
const LONG_WIDTH: usize = 1000;
/// Between columns.
pub const SEP: &str = " │ ";
const SEP_WIDTH: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Header {
    /// The first non-metadata line names the columns.
    First,
    /// A `#`-prefixed line just before the data names them (`#CHROM`, `#chrom`).
    Hash,
    /// The first non-metadata line is pinned like a header but isn't one:
    /// Matrix Market's line of dimensions.
    Pinned,
    None,
}

/// How a file's lines split into columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub label: &'static str,
    delim: u8,
    /// CSV-style `"quoted, fields"` with `""` for a literal quote.
    quotes: bool,
    /// Lines starting with any of these are shown as plain text.
    meta: &'static [&'static [u8]],
    header: Header,
    /// The last column isn't cut at MAX_WIDTH (an archive listing's names).
    wide_last: bool,
    /// Column names from the format's specification, for files that don't
    /// name their columns. A header line in the file takes precedence.
    names: &'static [&'static str],
    /// Files starting with this are another format with the same extension.
    not: &'static [u8],
}

const fn fmt(
    label: &'static str,
    delim: u8,
    quotes: bool,
    meta: &'static [&'static [u8]],
    header: Header,
) -> Format {
    Format {
        label,
        delim,
        quotes,
        meta,
        header,
        wide_last: false,
        names: &[],
        not: b"",
    }
}

/// A tab-separated format with no header line, whose columns are `names`.
const fn named(
    label: &'static str,
    meta: &'static [&'static [u8]],
    header: Header,
    names: &'static [&'static str],
) -> Format {
    Format {
        names,
        ..fmt(label, b'\t', false, meta, header)
    }
}

const CSV: Format = fmt("CSV", b',', true, &[], Header::First);
const TSV: Format = fmt("TSV", b'\t', false, &[], Header::First);
pub const VCF: Format = fmt("VCF", b'\t', false, &[b"##"], Header::Hash);
const UCSC_META: &[&[u8]] = &[b"#", b"track", b"browser"];
const BED: Format = named(
    "BED",
    UCSC_META,
    Header::Hash,
    &[
        "chrom",
        "chromStart",
        "chromEnd",
        "name",
        "score",
        "strand",
        "thickStart",
        "thickEnd",
        "itemRgb",
        "blockCount",
        "blockSizes",
        "blockStarts",
    ],
);
const BEDGRAPH: Format = named(
    "bedGraph",
    UCSC_META,
    Header::Hash,
    &["chrom", "chromStart", "chromEnd", "dataValue"],
);
const NARROWPEAK: Format = named(
    "narrowPeak",
    UCSC_META,
    Header::Hash,
    &[
        "chrom",
        "chromStart",
        "chromEnd",
        "name",
        "score",
        "strand",
        "signalValue",
        "pValue",
        "qValue",
        "peak",
    ],
);
const BROADPEAK: Format = named(
    "broadPeak",
    UCSC_META,
    Header::Hash,
    &[
        "chrom",
        "chromStart",
        "chromEnd",
        "name",
        "score",
        "strand",
        "signalValue",
        "pValue",
        "qValue",
    ],
);
const BEDPE: Format = named(
    "BEDPE",
    UCSC_META,
    Header::Hash,
    &[
        "chrom1", "start1", "end1", "chrom2", "start2", "end2", "name", "score", "strand1",
        "strand2",
    ],
);
const GTF: Format = named(
    "GTF",
    &[b"#"],
    Header::Hash,
    &[
        "seqname",
        "source",
        "feature",
        "start",
        "end",
        "score",
        "strand",
        "frame",
        "attribute",
    ],
);
const GFF: Format = named(
    "GFF",
    &[b"#"],
    Header::Hash,
    &[
        "seqid",
        "source",
        "type",
        "start",
        "end",
        "score",
        "strand",
        "phase",
        "attributes",
    ],
);
pub const SAM: Format = named(
    "SAM",
    &[b"@"],
    Header::None,
    &[
        "QNAME", "FLAG", "RNAME", "POS", "MAPQ", "CIGAR", "RNEXT", "PNEXT", "TLEN", "SEQ", "QUAL",
    ],
);
/// minimap2's Pairwise mApping Format; optional SAM-style tags follow.
const PAF: Format = named(
    "PAF",
    &[],
    Header::None,
    &[
        "qname", "qlen", "qstart", "qend", "strand", "tname", "tlen", "tstart", "tend", "matches",
        "alnlen", "mapq",
    ],
);
/// A FASTA index (`samtools faidx`); FASTQ indexes add qualOffset.
const FAI: Format = named(
    "FAI",
    &[],
    Header::None,
    &[
        "name",
        "length",
        "offset",
        "lineBases",
        "lineWidth",
        "qualOffset",
    ],
);
/// BLAT's PSL. Its optional `psLayout` header spans five lines, the
/// second of the column names starting with a tab.
const PSL: Format = named(
    "PSL",
    &[
        b"psLayout",
        b"match",
        b"\t",
        b"-",
        b"track",
        b"browser",
        b"#",
    ],
    Header::None,
    &[
        "matches",
        "misMatches",
        "repMatches",
        "nCount",
        "qNumInsert",
        "qBaseInsert",
        "tNumInsert",
        "tBaseInsert",
        "strand",
        "qName",
        "qSize",
        "qStart",
        "qEnd",
        "tName",
        "tSize",
        "tStart",
        "tEnd",
        "blockCount",
        "blockSizes",
        "qStarts",
        "tStarts",
    ],
);
/// UCSC gene predictions; the extended form adds five more columns.
const GENEPRED: Format = named(
    "genePred",
    &[b"#"],
    Header::Hash,
    &[
        "name",
        "chrom",
        "strand",
        "txStart",
        "txEnd",
        "cdsStart",
        "cdsEnd",
        "exonCount",
        "exonStarts",
        "exonEnds",
        "score",
        "name2",
        "cdsStartStat",
        "cdsEndStat",
        "exonFrames",
    ],
);
const REFFLAT: Format = named(
    "refFlat",
    &[b"#"],
    Header::Hash,
    &[
        "geneName",
        "name",
        "chrom",
        "strand",
        "txStart",
        "txEnd",
        "cdsStart",
        "cdsEnd",
        "exonCount",
        "exonStarts",
        "exonEnds",
    ],
);
/// BLAST's tabular output (`-outfmt 6`) with its default columns.
const BLAST: Format = named(
    "BLAST",
    &[b"#"],
    Header::None,
    &[
        "qseqid", "sseqid", "pident", "length", "mismatch", "gapopen", "qstart", "qend", "sstart",
        "send", "evalue", "bitscore",
    ],
);
/// Mutation Annotation Format: `#version` then a header line. A `.maf`
/// multiple alignment (`##maf`) isn't a table.
const MAF: Format = Format {
    not: b"##maf",
    ..fmt("MAF", b'\t', false, &[b"#"], Header::First)
};
/// Matrix Market (10x Genomics' `matrix.mtx`): `%` comments, a line of
/// dimensions (rows, columns, entries), then one entry per line.
const MTX: Format = Format {
    names: &["row", "column", "value"],
    ..fmt("MTX", b' ', false, &[b"%"], Header::Pinned)
};
/// 10x Genomics' features (or older genes) and barcodes files.
const FEATURES: Format = named("10x features", &[], Header::None, &["id", "name", "type"]);
const BARCODES: Format = named("10x barcodes", &[], Header::None, &["barcode"]);
/// featureCounts: a `# Program:featureCounts` line, then a header.
const FEATURECOUNTS: Format = fmt("featureCounts", b'\t', false, &[b"#"], Header::First);
/// STAR's splice junctions and per-gene counts.
const STAR_SJ: Format = named(
    "STAR junctions",
    &[],
    Header::None,
    &[
        "chrom",
        "intronStart",
        "intronEnd",
        "strand",
        "motif",
        "annotated",
        "unique",
        "multi",
        "maxOverhang",
    ],
);
const STAR_COUNTS: Format = named(
    "STAR counts",
    &[],
    Header::None,
    &["gene", "unstranded", "forward", "reverse"],
);

const COMPRESSED: [&str; 5] = [".gz", ".bgz", ".bz2", ".xz", ".zst"];

/// True for a file lyst shows as a table that needs no decompressing. Such
/// files skip the input preprocessor: lyst lays them out itself, and
/// lesspipe would otherwise hand over its own already-formatted table.
pub fn reads_directly(name: &str) -> bool {
    let lower = name.to_lowercase();
    Format::for_name(&lower).is_some() && !COMPRESSED.iter().any(|z| lower.ends_with(z))
}

impl Format {
    /// The format implied by a file name, looking past compression suffixes
    /// (`calls.vcf.gz` is decompressed before it's shown).
    pub fn for_name(name: &str) -> Option<Format> {
        let lower = name.to_lowercase();
        let mut stem = lower.as_str();
        for z in COMPRESSED {
            stem = stem.strip_suffix(z).unwrap_or(stem);
        }
        let base = stem.rsplit(['/', '\\']).next().unwrap_or(stem);
        // Tools' output files known by their whole names.
        match base {
            "features.tsv" | "genes.tsv" => return Some(FEATURES),
            "barcodes.tsv" => return Some(BARCODES),
            _ if base.ends_with("sj.out.tab") => return Some(STAR_SJ),
            _ if base.ends_with("readspergene.out.tab") => return Some(STAR_COUNTS),
            _ if base.ends_with(".genes.results") || base.ends_with(".isoforms.results") => {
                return Some(TSV);
            }
            _ => {}
        }
        let ext = base.rsplit_once('.').map(|(_, e)| e)?;
        Some(match ext {
            "csv" => CSV,
            "tsv" | "tab" | "sf" => TSV,
            "vcf" => VCF,
            "bed" => BED,
            "bedgraph" | "bdg" => BEDGRAPH,
            "narrowpeak" => NARROWPEAK,
            "broadpeak" => BROADPEAK,
            "bedpe" => BEDPE,
            "gtf" => GTF,
            "gff" | "gff3" => GFF,
            "sam" => SAM,
            "paf" => PAF,
            "fai" => FAI,
            "psl" => PSL,
            "genepred" => GENEPRED,
            "refflat" => REFFLAT,
            "m8" | "blast6" | "outfmt6" => BLAST,
            "maf" => MAF,
            "mtx" => MTX,
            _ => return None,
        })
    }

    /// The format of a document: from its name, unless its contents say
    /// that's wrong, or else from its contents.
    pub fn for_doc(doc: &Document) -> Option<Format> {
        let by_name = Format::for_name(&doc.name)
            .filter(|f| f.not.is_empty() || !doc.head(f.not.len()).starts_with(f.not));
        by_name.or_else(|| {
            doc.line(0)
                .1
                .starts_with(b"# Program:featureCounts")
                .then_some(FEATURECOUNTS)
        })
    }

    /// Guesses the separator from the first lines: the one found on the
    /// most lines, preferring a consistent count per line.
    pub fn sniff(doc: &Document) -> Option<Format> {
        let lines: Vec<std::borrow::Cow<[u8]>> = (0..doc.line_count().min(200))
            .map(|i| doc.line(i).1)
            .filter(|l| !l.is_empty() && !l.starts_with(b"#"))
            .take(50)
            .collect();
        let candidates = [
            (b'\t', "TSV", false),
            (b',', "CSV", true),
            (b';', "SSV", true),
            (b'|', "PSV", false),
        ];
        let mut best: Option<(usize, usize, Format)> = None;
        for (d, label, quotes) in candidates {
            let counts: Vec<usize> = lines
                .iter()
                .map(|l| l.iter().filter(|&&b| b == d).count())
                .collect();
            let present = counts.iter().filter(|&&c| c > 0).count();
            if present == 0 {
                continue;
            }
            let consistent = counts.iter().filter(|&&c| c == counts[0]).count();
            let score = (present, consistent);
            if best.is_none_or(|(p, c, _)| score > (p, c)) {
                best = Some((
                    present,
                    consistent,
                    fmt(label, d, quotes, &[], Header::First),
                ));
            }
        }
        best.map(|(_, _, f)| f)
    }

    /// An archive's table of contents (see `archive.rs`): tab-separated,
    /// `#` summary lines, a header row, and names in the last column.
    pub fn listing(label: &'static str) -> Format {
        Format {
            wide_last: true,
            ..fmt(label, b'\t', false, &[b"#"], Header::First)
        }
    }

    /// This format under another name: BAM shown as SAM is labeled "BAM".
    pub const fn labeled(self, label: &'static str) -> Format {
        Format { label, ..self }
    }

    /// A table converted from a data file (see `data`): tab-separated,
    /// with a header row and nothing else.
    pub fn data(label: &'static str) -> Format {
        fmt(label, b'\t', false, &[], Header::First)
    }

    /// Widest column `k` of `n` grows.
    fn max_width(&self, k: usize, n: usize) -> usize {
        if self.wide_last && k + 1 == n {
            LONG_WIDTH
        } else {
            MAX_WIDTH
        }
    }

    pub fn same_separator(&self, other: &Format) -> bool {
        self.delim == other.delim
    }

    fn is_meta(&self, line: &[u8]) -> bool {
        line.is_empty() || self.meta.iter().any(|m| line.starts_with(m))
    }
}

/// A field's bytes within its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    /// Where the field begins, including any opening quote.
    raw_start: usize,
    /// The displayed contents (inside quotes, for a quoted field).
    start: usize,
    end: usize,
    quoted: bool,
}

pub fn split(line: &[u8], delim: u8, quotes: bool) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut i = 0;
    loop {
        let raw_start = i;
        let (start, end, quoted, rest) = if quotes && line.get(i) == Some(&b'"') {
            let start = i + 1;
            let mut j = start;
            let end = loop {
                match line.get(j) {
                    None => break j,
                    Some(b'"') if line.get(j + 1) == Some(&b'"') => j += 2,
                    Some(b'"') => {
                        j += 1;
                        break j - 1;
                    }
                    Some(_) => j += 1,
                }
            };
            // Anything between the closing quote and the separator is dropped.
            (start, end, true, j)
        } else {
            let end = memchr(delim, &line[i..]).map_or(line.len(), |p| i + p);
            (i, end, false, end)
        };
        fields.push(Field {
            raw_start,
            start,
            end,
            quoted,
        });
        match memchr(delim, &line[rest.min(line.len())..]) {
            Some(p) => i = rest + p + 1,
            None => break,
        }
    }
    fields
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// Shown as plain text (`##` lines, comments, blank lines).
    Meta,
    Header,
    Data,
}

/// A screen cell of a table row; `col` is `None` for separators.
#[derive(Clone, Copy, Debug)]
pub struct TCell {
    pub cell: Cell,
    pub col: Option<usize>,
}

/// Lays out bytes as cells: `(bytes, max_cols) -> cells`.
pub type Lay<'a> = dyn Fn(&[u8], usize) -> Vec<Cell> + 'a;

pub struct Table {
    pub format: Format,
    /// The line naming the columns, if any.
    pub header: Option<usize>,
    /// Display width of each column. Only grows, so columns stay put as you
    /// scroll back over rows already seen.
    widths: Vec<usize>,
    /// Color each column differently.
    pub colors: bool,
    /// Keep the first column in view when scrolling sideways.
    pub pin: bool,
    /// The selected column (0-based), which sorting uses.
    pub cursor: usize,
}

impl Table {
    pub fn new(doc: &Document, format: Format, lay: &Lay) -> Self {
        let limit = doc.line_count().min(10_000);
        let header = match format.header {
            Header::First | Header::Pinned => (0..limit).find(|&i| !format.is_meta(&doc.line(i).1)),
            Header::Hash => {
                let mut h = None;
                for i in 0..limit {
                    let text = doc.line(i).1;
                    let l: &[u8] = &text;
                    if l.starts_with(b"#")
                        && !l.starts_with(b"##")
                        && memchr(format.delim, l).is_some()
                    {
                        h = Some(i);
                    } else if !format.is_meta(l) {
                        break;
                    }
                }
                h
            }
            Header::None => None,
        };
        let mut t = Table {
            format,
            header,
            widths: Vec::new(),
            colors: true,
            pin: true,
            cursor: 0,
        };
        // Size the columns from the start of the file; rows seen later can widen them.
        let mut bytes = 0;
        for i in 0..doc.line_count().min(1000) {
            let text = doc.line(i).1;
            let l: &[u8] = &text;
            bytes += l.len();
            if bytes > 1 << 20 {
                break;
            }
            if t.kind(i, l) != RowKind::Meta {
                t.measure(l, lay);
            }
        }
        t
    }

    /// True for lines shown as plain text rather than as a row.
    pub fn is_meta(&self, bytes: &[u8]) -> bool {
        self.format.is_meta(bytes)
    }

    /// The contents of column `k` (0-based) of a line; empty if it's short.
    pub fn field<'a>(&self, line: &'a [u8], k: usize) -> &'a [u8] {
        self.split(line)
            .get(k)
            .map_or(&[], |f| &line[f.start..f.end])
    }

    pub fn kind(&self, line: usize, bytes: &[u8]) -> RowKind {
        if self.header == Some(line) {
            RowKind::Header
        } else if self.format.is_meta(bytes) {
            RowKind::Meta
        } else {
            RowKind::Data
        }
    }

    fn split(&self, line: &[u8]) -> Vec<Field> {
        split(line, self.format.delim, self.format.quotes)
    }

    /// Widens columns to fit this row.
    pub fn measure(&mut self, line: &[u8], lay: &Lay) {
        let fields = self.split(line);
        for (k, f) in fields.iter().enumerate() {
            let max = self.format.max_width(k, fields.len());
            let w = field_cells(line, f, lay, max)
                .iter()
                .map(|c| c.width as usize)
                .sum::<usize>()
                .clamp(1, max);
            match self.widths.get_mut(k) {
                Some(cur) => *cur = (*cur).max(w),
                None => self.widths.push(w),
            }
        }
    }

    /// Screen column where each column starts.
    /// Display width of column `k` so far.
    pub fn column_width(&self, k: usize) -> usize {
        self.widths.get(k).copied().unwrap_or(0)
    }

    /// The name of column `k`: from the header line, or else the format's.
    pub fn column_name(&self, doc: &Document, k: usize) -> Option<String> {
        let from_file = self
            .header
            .filter(|_| self.format.header != Header::Pinned)
            .map(|h| {
                String::from_utf8_lossy(self.field(&doc.line(h).1, k))
                    .trim_start_matches('#')
                    .trim()
                    .to_string()
            });
        match from_file {
            Some(name) => (!name.is_empty()).then_some(name),
            None => self.format.names.get(k).map(|n| n.to_string()),
        }
    }

    pub fn column_starts(&self) -> Vec<usize> {
        let mut x = 0;
        self.widths
            .iter()
            .map(|w| {
                let s = x;
                x += w + SEP_WIDTH;
                s
            })
            .collect()
    }

    /// Lays out one row: fields padded or cut to their column widths, with
    /// separators between them. Every cell keeps its byte offset in the line.
    pub fn row_cells(&self, line: &[u8], lay: &Lay) -> Vec<TCell> {
        let fields = self.split(line);
        let mut out = Vec::new();
        let plain = |ch, byte| Cell {
            ch,
            width: 1,
            kind: CellKind::Text,
            byte,
            ansi: Default::default(),
        };
        for (k, f) in fields.iter().enumerate() {
            if k > 0 {
                let byte = f.raw_start.saturating_sub(1);
                out.extend(SEP.chars().map(|ch| TCell {
                    cell: plain(ch, byte),
                    col: None,
                }));
            }
            let max = self.format.max_width(k, fields.len());
            let cells = field_cells(line, f, lay, max);
            let natural: usize = cells.iter().map(|c| c.width as usize).sum();
            let width = self.widths.get(k).copied().unwrap_or(natural.clamp(1, max));
            let col = Some(k);
            let mut used = 0;
            if natural > width {
                for c in &cells {
                    if used + c.width as usize > width - 1 {
                        out.push(TCell {
                            cell: Cell {
                                ch: '…',
                                width: 1,
                                ..*c
                            },
                            col,
                        });
                        used += 1;
                        break;
                    }
                    used += c.width as usize;
                    out.push(TCell { cell: *c, col });
                }
            } else {
                out.extend(cells.iter().map(|&cell| TCell { cell, col }));
                used = natural;
            }
            if k + 1 < fields.len() {
                out.extend((used..width).map(|_| TCell {
                    cell: plain(' ', f.end),
                    col,
                }));
            }
        }
        out
    }
}

/// Cells for a field's displayed text, with `""` shown as one quote.
fn field_cells(line: &[u8], f: &Field, lay: &Lay, max: usize) -> Vec<Cell> {
    let inner = &line[f.start..f.end];
    // Long fields are cut at `max` anyway; don't lay out megabytes.
    let mut cells = lay(inner, max * 2 + 2);
    for c in &mut cells {
        c.byte += f.start;
    }
    if f.quoted {
        let mut skip = Vec::new();
        let mut k = 0;
        while k < inner.len() {
            if inner[k] == b'"' && inner.get(k + 1) == Some(&b'"') {
                skip.push(f.start + k + 1);
                k += 2;
            } else {
                k += 1;
            }
        }
        cells.retain(|c| !skip.contains(&c.byte));
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::{self, Encoding};

    fn lay(b: &[u8], max: usize) -> Vec<Cell> {
        encoding::layout(b, Encoding::Utf8, 8, max, false)
    }

    fn texts(line: &str, delim: u8, quotes: bool) -> Vec<String> {
        let b = line.as_bytes();
        split(b, delim, quotes)
            .iter()
            .map(|f| {
                field_cells(b, f, &lay, MAX_WIDTH)
                    .iter()
                    .map(|c| c.ch)
                    .collect()
            })
            .collect()
    }

    fn row(t: &Table, line: &str) -> String {
        t.row_cells(line.as_bytes(), &lay)
            .iter()
            .map(|c| c.cell.ch)
            .collect()
    }

    fn doc(name: &str, s: &str) -> Document {
        Document::from_bytes(name, s.as_bytes().to_vec())
    }

    #[test]
    fn splitting_plain_and_quoted_fields() {
        assert_eq!(texts("a,b,,c,", b',', true), ["a", "b", "", "c", ""]);
        assert_eq!(texts("", b',', true), [""]);
        assert_eq!(texts(r#""x, y",2"#, b',', true), ["x, y", "2"]);
        assert_eq!(texts(r#""say ""hi""",z"#, b',', true), [r#"say "hi""#, "z"]);
        // An unterminated quote runs to the end of the line.
        assert_eq!(texts(r#""open,still"#, b',', true), ["open,still"]);
        // Without quoting, quotes are ordinary text.
        assert_eq!(texts("\"a\tb\"\tc", b'\t', false), ["\"a", "b\"", "c"]);
    }

    #[test]
    fn unquoting_keeps_byte_offsets() {
        let b = br#"1,"a""b""#;
        let f = split(b, b',', true);
        let cells = field_cells(b, &f[1], &lay, MAX_WIDTH);
        let bytes: Vec<usize> = cells.iter().map(|c| c.byte).collect();
        assert_eq!(bytes, [3, 4, 6], "a, the first quote of the pair, b");
    }

    #[test]
    fn formats_from_file_names() {
        let label = |n| Format::for_name(n).map(|f| f.label);
        assert_eq!(label("data.CSV"), Some("CSV"));
        assert_eq!(label("x.tsv"), Some("TSV"));
        assert_eq!(label("calls.vcf.gz"), Some("VCF"));
        assert_eq!(label("peaks.narrowPeak"), Some("narrowPeak"));
        assert_eq!(label("signal.bedGraph.gz"), Some("bedGraph"));
        assert_eq!(label("loops.bedpe"), Some("BEDPE"));
        assert_eq!(label("aln.paf.zst"), Some("PAF"));
        assert_eq!(label("/ref/hg38.fa.fai"), Some("FAI"));
        assert_eq!(label("hits.psl"), Some("PSL"));
        assert_eq!(label("refGene.genePred"), Some("genePred"));
        assert_eq!(label("hits.m8"), Some("BLAST"));
        assert_eq!(label("tcga.maf.gz"), Some("MAF"));
        assert_eq!(label("filtered/matrix.mtx.gz"), Some("MTX"));
        assert_eq!(label("filtered/features.tsv.gz"), Some("10x features"));
        assert_eq!(label("filtered/barcodes.tsv.gz"), Some("10x barcodes"));
        assert_eq!(label("other/genes.tsv"), Some("10x features"));
        assert_eq!(
            label("my_barcodes.tsv"),
            Some("TSV"),
            "only the 10x name itself"
        );
        assert_eq!(label("s1_SJ.out.tab"), Some("STAR junctions"));
        assert_eq!(label("s1_ReadsPerGene.out.tab"), Some("STAR counts"));
        assert_eq!(label("quant.sf"), Some("TSV"));
        assert_eq!(label("s1.genes.results"), Some("TSV"));
        assert_eq!(label("plot.gp"), None, "gnuplot, not genePred");
        assert_eq!(label("genes.gff3.bgz"), Some("GFF"));
        assert_eq!(label("reads.sam"), Some("SAM"));
        assert_eq!(label("notes.txt"), None);
        assert_eq!(label("Makefile"), None);
    }

    #[test]
    fn only_uncompressed_table_files_skip_preprocessing() {
        assert!(reads_directly("/data/people.CSV"));
        assert!(reads_directly("calls.vcf"));
        assert!(!reads_directly("calls.vcf.gz"));
        assert!(!reads_directly("notes.txt"));
        assert!(!reads_directly("archive.tar.gz"));
    }

    #[test]
    fn sniffing_the_separator() {
        let label = |s| Format::sniff(&doc("x", s)).map(|f| f.label);
        assert_eq!(label("a,b,c\n1,2,3\n"), Some("CSV"));
        assert_eq!(label("a\tb\n1\t2\n"), Some("TSV"));
        assert_eq!(
            label("a;b;c\n1;2,5;3\n4;5;6\n"),
            Some("SSV"),
            "semicolons on every line beat a stray comma"
        );
        assert_eq!(
            label("# a,b\nx|y\n"),
            Some("PSV"),
            "comment lines are ignored"
        );
        assert_eq!(label("just words\nhere\n"), None);
    }

    #[test]
    fn headers_and_metadata() {
        let vcf = doc(
            "x.vcf",
            "##fileformat=VCFv4.2\n##INFO=<x>\n#CHROM\tPOS\tID\nchr1\t100\trs1\n",
        );
        let t = Table::new(&vcf, VCF, &lay);
        assert_eq!(t.header, Some(2));
        assert_eq!(t.kind(0, &vcf.line(0).1), RowKind::Meta);
        assert_eq!(t.kind(3, &vcf.line(3).1), RowKind::Data);

        let bed = doc("x.bed", "track name=x\n#chrom\tstart\tend\nchr1\t1\t5\n");
        assert_eq!(Table::new(&bed, BED, &lay).header, Some(1));
        let bed = doc("x.bed", "# just a comment\nchr1\t1\t5\n");
        assert_eq!(Table::new(&bed, BED, &lay).header, None);

        let csv = doc("x.csv", "name,age\nann,3\n");
        assert_eq!(Table::new(&csv, CSV, &lay).header, Some(0));
        let sam = doc("x.sam", "@HD\tVN:1.6\nr1\t0\tchr1\n");
        let t = Table::new(&sam, SAM, &lay);
        assert_eq!(t.header, None);
        assert_eq!(t.kind(0, &sam.line(0).1), RowKind::Meta);
    }

    #[test]
    fn content_overrides_and_detects_formats() {
        let label = |name, s| Format::for_doc(&doc(name, s)).map(|f| f.label);
        assert_eq!(
            label("x.maf", "#version 2.4\nHugo_Symbol\tChromosome\nTP53\t17\n"),
            Some("MAF")
        );
        assert_eq!(
            label(
                "x.maf",
                "##maf version=1\na score=0\ns hg38.chr1 0 3 + 10 ACG\n"
            ),
            None,
            "an alignment"
        );
        let fc = "# Program:featureCounts v2.0.6; Command:...\nGeneid\tChr\tStart\ts1.bam\nG1\tchr1\t5\t3\n";
        assert_eq!(label("counts.txt", fc), Some("featureCounts"));
        assert_eq!(
            Table::new(&doc("counts.txt", fc), FEATURECOUNTS, &lay).header,
            Some(1)
        );
        assert_eq!(label("notes.txt", "# a comment\nplain text\n"), None);
    }

    #[test]
    fn column_names_from_the_file_or_the_format() {
        let name = |t: &Table, d: &Document, k| t.column_name(d, k);
        let paf = doc(
            "a.paf",
            "r1\t100\t0\t100\t+\tchr1\t5000\t10\t110\t98\t100\t60\ttp:A:P\n",
        );
        let t = Table::new(&paf, PAF, &lay);
        assert_eq!(t.header, None);
        assert_eq!(name(&t, &paf, 0).as_deref(), Some("qname"));
        assert_eq!(name(&t, &paf, 11).as_deref(), Some("mapq"));
        assert_eq!(name(&t, &paf, 12), None, "tags aren't named");

        // A header line in the file wins over the format's names, even where it has none.
        let bed = doc("x.bed", "#chrom\tbegin\tfinish\nchr1\t1\t5\tx\n");
        let t = Table::new(&bed, BED, &lay);
        assert_eq!(name(&t, &bed, 1).as_deref(), Some("begin"));
        assert_eq!(name(&t, &bed, 3), None);
        let bed = doc("x.bed", "track name=x\nchr1\t1\t5\n");
        assert_eq!(
            name(&Table::new(&bed, BED, &lay), &bed, 1).as_deref(),
            Some("chromStart")
        );

        let sam = doc("x.sam", "@HD\tVN:1.6\nr1\t0\tchr1\n");
        assert_eq!(
            name(&Table::new(&sam, SAM, &lay), &sam, 5).as_deref(),
            Some("CIGAR")
        );
    }

    #[test]
    fn psl_header_lines_are_metadata() {
        let psl = doc(
            "x.psl",
            "psLayout version 3\n\nmatch\tmis- \trep.\n\tmatch\tmatch\n---------------------\n20\t0\t0\n",
        );
        let t = Table::new(&psl, PSL, &lay);
        let kinds: Vec<RowKind> = (0..psl.line_count())
            .map(|i| t.kind(i, &psl.line(i).1))
            .collect();
        assert_eq!(kinds[..5], [RowKind::Meta; 5]);
        assert_eq!(kinds[5], RowKind::Data);
    }

    #[test]
    fn matrix_market_pins_its_dimensions_and_names_its_columns() {
        let mtx = doc(
            "matrix.mtx",
            "%%MatrixMarket matrix coordinate integer general\n%\n3 2 2\n1 1 5\n3 2 7\n",
        );
        let t = Table::new(&mtx, MTX, &lay);
        assert_eq!(t.header, Some(2), "the dimensions line stays at the top");
        assert_eq!(t.column_name(&mtx, 0).as_deref(), Some("row"), "not \"3\"");
        assert_eq!(t.column_name(&mtx, 2).as_deref(), Some("value"));
        assert_eq!(row(&t, "1 1 5"), "1 │ 1 │ 5");
    }

    #[test]
    fn rows_are_padded_into_columns() {
        let d = doc("x.csv", "name,n\nann,3\nbartholomew,12\n");
        let t = Table::new(&d, CSV, &lay);
        assert_eq!(row(&t, "name,n"), "name        │ n");
        assert_eq!(row(&t, "ann,3"), "ann         │ 3");
        assert_eq!(t.column_starts(), [0, 14]);
        // Extra fields beyond the known columns still show.
        assert_eq!(row(&t, "x,y,z"), "x           │ y  │ z");
    }

    #[test]
    fn long_fields_are_cut_and_columns_grow() {
        let long = "x".repeat(60);
        let d = doc("x.tsv", &format!("a\tb\n{long}\tq\n"));
        let mut t = Table::new(&d, TSV, &lay);
        let r = row(&t, &format!("{long}\tq"));
        assert_eq!(r, format!("{}… │ q", "x".repeat(MAX_WIDTH - 1)));
        // A row seen later widens its column.
        t.measure(b"a\twider\tz", &lay);
        assert!(row(&t, "a\tb\tc").ends_with("│ b     │ c"));
    }
}
