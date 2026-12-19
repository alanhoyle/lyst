//! BAM and BCF, the binary forms of SAM alignments and VCF variants, read
//! with [noodles](https://github.com/zaeleus/noodles) and shown as the SAM
//! or VCF text they stand for, header included, like `samtools view -h`
//! or `bcftools view`. Table view then lays them out as it does SAM and VCF.
//!
//! Both are recognized by their magic (`BAM\1`, `BCF\2`), raw or, as
//! usual, inside BGZF compression. Records are converted from the start
//! until the text reaches `MAX_TEXT`; the rest of the file isn't read.

#[cfg(test)]
use super::MAX_TEXT;
use super::{Kind, Table};
use crate::archive::{Cancelable, Contents, Origin};
use noodles::sam::alignment::io::Write as _;
use noodles::vcf::variant::io::Write as _;
use noodles::{bam, bcf, sam, vcf};
use std::io::{self, BufReader, Read};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const BAM_MAGIC: &[u8] = b"BAM\x01";
const BCF_MAGIC: &[u8] = b"BCF\x02";

/// BAM or BCF, from the first bytes of a file (`head`) and, when they're
/// gzip, the first bytes they decompress to.
pub(crate) fn detect(origin: &Origin, head: &[u8]) -> Option<Kind> {
    let kind = |b: &[u8]| {
        if b.starts_with(BAM_MAGIC) {
            Some(Kind::Bam)
        } else if b.starts_with(BCF_MAGIC) {
            Some(Kind::Bcf)
        } else {
            None
        }
    };
    if let Some(k) = kind(head) {
        return Some(k);
    }
    // BGZF is gzip; both formats are always written with it in practice.
    if !head.starts_with(&[0x1f, 0x8b]) {
        return None;
    }
    let inner = super::read_up_to(
        &mut flate2::read::MultiGzDecoder::new(origin.reader().ok()?),
        4,
    );
    kind(&inner)
}

/// Whether the file at `origin` starts with the magic itself, uncompressed.
fn is_raw(origin: &Origin) -> io::Result<bool> {
    let head = super::read_up_to(&mut origin.reader()?, 4);
    Ok(head == BAM_MAGIC || head == BCF_MAGIC)
}

pub fn load(origin: &Origin, kind: Kind, cancel: &AtomicBool) -> io::Result<Contents> {
    let src = BufReader::with_capacity(
        256 << 10,
        Cancelable {
            inner: origin.reader()?,
            cancel,
        },
    );
    let raw = is_raw(origin)?;
    let table = match (kind, raw) {
        (Kind::Bam, false) => bam_text(bam::io::Reader::new(src))?,
        (Kind::Bam, true) => bam_text(bam::io::Reader::from(src))?,
        (Kind::Bcf, false) => bcf_text(bcf::io::Reader::new(src))?,
        (Kind::Bcf, true) => bcf_text(bcf::io::Reader::from(src))?,
        _ => return Err(super::invalid("not BAM or BCF")),
    };
    Ok(Contents::Table(Arc::new(table)))
}

/// How reading the records ended, for the description.
struct Ending {
    records: usize,
    /// More records follow that weren't converted.
    cut: bool,
    /// The file broke partway: why.
    error: Option<String>,
}

impl Ending {
    /// What to tell someone viewing it, if it isn't all there.
    fn note(&self, one: &str, many: &str) -> Option<String> {
        let n = super::plural(self.records, one, many);
        match &self.error {
            Some(e) => Some(format!(
                "Showing the first {n}; the file can't be read past them: {e}"
            )),
            None if self.cut => Some(format!(
                "Showing the first {n}; the rest is too large to show"
            )),
            None => None,
        }
    }

    fn describe(&self, what: &str, one: &str, many: &str) -> String {
        let mut s = format!("{what}: {}", super::plural(self.records, one, many));
        if self.cut {
            s += &format!(
                " (only the first {} are shown)",
                super::plural(self.records, one, many)
            );
        }
        if let Some(e) = &self.error {
            s += &format!(" (reading stopped early: {e})");
        }
        s
    }
}

impl Ending {
    fn new() -> Ending {
        Ending {
            records: 0,
            cut: false,
            error: None,
        }
    }

    /// Handles the result of reading a record: whether to convert it.
    /// A damaged record (or a canceled read) after some good ones ends
    /// the table there; cancellation is reported by `data::load`.
    fn read(&mut self, r: io::Result<usize>) -> io::Result<bool> {
        match r {
            Ok(n) => Ok(n > 0),
            Err(e) if self.records > 0 => {
                self.error = Some(e.to_string());
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// Counts a converted record: whether there's room for another.
    fn wrote(&mut self, text_len: usize) -> bool {
        self.records += 1;
        self.cut = text_len > crate::job::limits().text;
        !self.cut
    }
}

fn bam_text<R: Read>(mut reader: bam::io::Reader<R>) -> io::Result<Table> {
    let header = reader.read_header()?;
    let mut writer = sam::io::Writer::new(Vec::new());
    writer.write_header(&header)?;
    let mut record = bam::Record::default();
    let mut end = Ending::new();
    while end.read(reader.read_record(&mut record))? {
        writer.write_alignment_record(&header, &record)?;
        if !end.wrote(writer.get_ref().len()) {
            break;
        }
    }
    let refs = header.reference_sequences().len();
    let about = format!(
        "{}, {}",
        end.describe("BAM file", "alignment", "alignments"),
        super::plural(refs, "reference sequence", "reference sequences")
    );
    let text = writer.into_inner();
    Ok(Table {
        text: text.into(),
        label: "BAM",
        about,
        rows: end.records,
        cols: 11,
        format: Some(crate::table::SAM.labeled("BAM")),
        note: end.note("alignment", "alignments"),
    })
}

fn bcf_text<R: Read>(mut reader: bcf::io::Reader<R>) -> io::Result<Table> {
    let header = reader.read_header()?;
    let mut writer = vcf::io::Writer::new(Vec::new());
    writer.write_variant_header(&header)?;
    let mut record = bcf::Record::default();
    let mut end = Ending::new();
    while end.read(reader.read_record(&mut record))? {
        writer.write_variant_record(&header, &record)?;
        if !end.wrote(writer.get_ref().len()) {
            break;
        }
    }
    let samples = header.sample_names().len();
    let about = format!(
        "{}, {}",
        end.describe("BCF file", "variant", "variants"),
        super::plural(samples, "sample", "samples")
    );
    let text = writer.into_inner();
    // The eight fixed columns, then FORMAT and one per sample.
    let cols = 8 + if samples > 0 { samples + 1 } else { 0 };
    Ok(Table {
        text: text.into(),
        label: "BCF",
        about,
        rows: end.records,
        cols,
        format: Some(crate::table::VCF.labeled("BCF")),
        note: end.note("variant", "variants"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const SAM_TEXT: &str = "@HD\tVN:1.6\tSO:coordinate\n\
        @SQ\tSN:chr1\tLN:1000\n\
        @SQ\tSN:chr2\tLN:500\n\
        r1\t99\tchr1\t10\t60\t4M\t=\t30\t24\tACGT\tIIII\tNM:i:0\n\
        r2\t147\tchr1\t30\t60\t2M1I1M\t=\t10\t-24\tTTGA\t####\tNM:i:1\n\
        r3\t4\t*\t0\t0\t*\t*\t0\t0\tGG\t!!\n";

    pub(crate) const VCF_TEXT: &str = "##fileformat=VCFv4.4\n\
        ##INFO=<ID=DP,Number=1,Type=Integer,Description=\"Depth\">\n\
        ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"Genotype\">\n\
        ##contig=<ID=chr1,length=1000>\n\
        #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ts1\ts2\n\
        chr1\t5\trs1\tA\tG\t50\tPASS\tDP=7\tGT\t0/1\t1|1\n\
        chr1\t9\t.\tC\tT,G\t.\t.\t.\tGT\t./.\t0/2\n";

    /// `SAM_TEXT` as BAM, BGZF-compressed or not.
    pub(crate) fn bam(compressed: bool) -> Vec<u8> {
        let mut reader = sam::io::Reader::new(SAM_TEXT.as_bytes());
        let header = reader.read_header().unwrap();
        let records: Vec<sam::Record> = reader.records().map(Result::unwrap).collect();
        if compressed {
            let mut w = bam::io::Writer::new(Vec::new());
            w.write_alignment_header(&header).unwrap();
            for r in &records {
                w.write_alignment_record(&header, r).unwrap();
            }
            w.into_inner().finish().unwrap()
        } else {
            let mut w = bam::io::Writer::from(Vec::new());
            w.write_alignment_header(&header).unwrap();
            for r in &records {
                w.write_alignment_record(&header, r).unwrap();
            }
            w.into_inner()
        }
    }

    /// `VCF_TEXT` as BCF.
    pub(crate) fn bcf() -> Vec<u8> {
        let mut reader = vcf::io::Reader::new(VCF_TEXT.as_bytes());
        let header = reader.read_header().unwrap();
        let mut w = bcf::io::Writer::new(Vec::new());
        w.write_variant_header(&header).unwrap();
        for r in reader.records() {
            w.write_variant_record(&header, &r.unwrap()).unwrap();
        }
        w.into_inner().finish().unwrap()
    }

    fn table(bytes: Vec<u8>) -> (Option<Kind>, Arc<Table>) {
        let origin = Origin::Bytes(bytes.into());
        let head = super::super::read_up_to(&mut origin.reader().unwrap(), 512);
        let kind = detect(&origin, &head);
        match load(&origin, kind.unwrap(), &AtomicBool::new(false)).unwrap() {
            Contents::Table(t) => (kind, t),
            _ => panic!("not a table"),
        }
    }

    #[test]
    fn bam_shows_as_its_sam_text() {
        for compressed in [true, false] {
            let (kind, t) = table(bam(compressed));
            assert_eq!(kind, Some(Kind::Bam));
            assert_eq!(
                std::str::from_utf8(&t.text).unwrap(),
                SAM_TEXT,
                "compressed: {compressed}"
            );
            assert_eq!(t.about, "BAM file: 3 alignments, 2 reference sequences");
            assert_eq!(t.format, Some(crate::table::SAM.labeled("BAM")));
            assert_eq!(t.label, "BAM");
            assert_eq!(t.note, None);
        }
    }

    #[test]
    fn bcf_shows_as_its_vcf_text() {
        let (kind, t) = table(bcf());
        assert_eq!(kind, Some(Kind::Bcf));
        let text = std::str::from_utf8(&t.text).unwrap();
        // BCF adds an IDX to each header record and may add PASS; the
        // records come back as they were.
        let body = |s: &str| {
            s.lines()
                .filter(|l| !l.starts_with("##"))
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(body(text), body(VCF_TEXT), "{text}");
        assert!(text.starts_with("##fileformat=VCFv4.4\n"), "{text}");
        assert_eq!(t.about, "BCF file: 2 variants, 2 samples");
        assert_eq!(t.cols, 11);
    }

    #[test]
    fn other_gzip_is_neither() {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut e, VCF_TEXT.as_bytes()).unwrap();
        let gz = e.finish().unwrap();
        let origin = Origin::Bytes(gz.clone().into());
        assert_eq!(detect(&origin, &gz), None);
        assert_eq!(detect(&origin, b"BAM"), None);
    }

    #[test]
    fn a_damaged_bam_shows_the_alignments_before_the_damage() {
        let raw = bam(false);
        // Cut into the last record.
        let origin = Origin::Bytes(raw[..raw.len() - 5].to_vec().into());
        let Contents::Table(t) = load(&origin, Kind::Bam, &AtomicBool::new(false)).unwrap() else {
            panic!()
        };
        assert_eq!(t.rows, 2);
        assert!(
            t.about
                .starts_with("BAM file: 2 alignments (reading stopped early: "),
            "{}",
            t.about
        );
        assert!(
            t.note
                .as_ref()
                .unwrap()
                .starts_with("Showing the first 2 alignments; the file can't be read")
        );
        // A header alone that's broken is an error.
        let origin = Origin::Bytes(raw[..10].to_vec().into());
        assert!(load(&origin, Kind::Bam, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn a_full_table_is_cut_after_the_record_that_fills_it() {
        let mut end = Ending::new();
        assert!(end.wrote(10));
        assert!(!end.wrote(MAX_TEXT + 1));
        assert_eq!((end.records, end.cut), (2, true));
        assert_eq!(
            end.describe("BAM file", "alignment", "alignments"),
            "BAM file: 2 alignments (only the first 2 alignments are shown)"
        );
        assert_eq!(
            end.note("alignment", "alignments").unwrap(),
            "Showing the first 2 alignments; the rest is too large to show"
        );
    }
}

/// Writes `samples/variants.bcf` from `samples/variants.vcf` (bcftools
/// isn't assumed to be installed): `cargo test -- --ignored sample_bcf`.
#[cfg(test)]
#[test]
#[ignore]
fn make_sample_bcf() {
    let mut reader = vcf::io::Reader::new(BufReader::new(
        std::fs::File::open("samples/variants.vcf").unwrap(),
    ));
    let mut header = reader.read_header().unwrap();
    // BCF needs every filter declared; the VCF leaves LowQual out.
    use vcf::header::record::value::{Map, map::Filter};
    header
        .filters_mut()
        .insert("LowQual".into(), Map::<Filter>::new("Quality below 40"));
    let mut w = bcf::io::Writer::new(std::fs::File::create("samples/variants.bcf").unwrap());
    w.write_variant_header(&header).unwrap();
    for r in reader.records() {
        w.write_variant_record(&header, &r.unwrap()).unwrap();
    }
    w.try_finish().unwrap();
}
