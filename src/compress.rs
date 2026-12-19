//! Single compressed files (gzip, bgzip, bzip2, xz, zstd), recognized by
//! their contents and decompressed into memory, so `calls.vcf.gz` opens
//! without a preprocessor.
//!
//! The whole file is decompressed before it's shown, up to
//! [`MAX_OUTPUT`]; past that only the start is kept, with a note saying so.
//! Damaged or cut-short data shows as much as could be decompressed.

use crate::archive::Origin;
use crate::data::invalid;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Most decompressed data kept in memory.
pub const MAX_OUTPUT: usize = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Gzip,
    /// Blocked gzip, as written by `bgzip` for tabix and bcftools.
    Bgzf,
    Bzip2,
    Xz,
    Zstd,
}

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Codec::Gzip => "gzip",
            Codec::Bgzf => "bgzip",
            Codec::Bzip2 => "bzip2",
            Codec::Xz => "xz",
            Codec::Zstd => "zstd",
        }
    }
}

/// How the file beginning with `head` is compressed, if it is. A few dozen
/// bytes of `head` are enough.
pub fn detect(head: &[u8]) -> Option<Codec> {
    if head.starts_with(&[0x1f, 0x8b, 8]) {
        // FEXTRA set, and the first extra subfield is BGZF's `BC`.
        let bgzf = head.get(3).is_some_and(|f| f & 4 != 0) && head.get(12..14) == Some(b"BC");
        Some(if bgzf { Codec::Bgzf } else { Codec::Gzip })
    } else if head.len() >= 10
        && head.starts_with(b"BZh")
        && (b'1'..=b'9').contains(&head[3])
        // A block's magic (pi), or the end of stream's (sqrt pi) when empty.
        && (head[4..10] == [0x31, 0x41, 0x59, 0x26, 0x53, 0x59] || head[4..10] == [0x17, 0x72, 0x45, 0x38, 0x50, 0x90])
    {
        Some(Codec::Bzip2)
    } else if head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        Some(Codec::Xz)
    } else if head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd])
        // A skippable frame first, as pzstd and seekable zstd write.
        || (head.len() >= 4 && (0x50..=0x5f).contains(&head[0]) && head[1..4] == [0x2a, 0x4d, 0x18])
    {
        Some(Codec::Zstd)
    } else {
        None
    }
}

/// A compressed file's contents.
#[derive(Debug)]
pub struct Unpacked {
    pub bytes: Vec<u8>,
    /// Why `bytes` isn't all of it: too large, or damaged part way.
    pub note: Option<String>,
}

/// Decompresses up to `limit` bytes of the file at `origin`. Fails if
/// canceled, or if nothing at all could be decompressed.
pub fn unpack(
    origin: &Origin,
    codec: Codec,
    limit: usize,
    cancel: &AtomicBool,
) -> io::Result<Unpacked> {
    let (mut bytes, stop, result) = decode(origin, Some(codec), limit, cancel)?;
    match (stop, result) {
        (Some(Stop::Canceled), _) => Err(crate::archive::canceled()),
        (Some(Stop::Full), _) => {
            // Keep whole lines.
            if let Some(end) = memchr::memrchr(b'\n', &bytes) {
                bytes.truncate(end + 1);
            }
            let note = format!(
                "Showing the first {} of the decompressed file; the rest is too large to hold in memory",
                size(bytes.len() as u64)
            );
            Ok(Unpacked {
                bytes,
                note: Some(note),
            })
        }
        (None, Ok(())) => Ok(Unpacked { bytes, note: None }),
        (None, Err(e)) if bytes.is_empty() => Err(invalid(format!(
            "{} data can't be decompressed: {e}",
            codec.label()
        ))),
        (None, Err(e)) => {
            let note = format!(
                "The {} data is damaged or cut short after {}: {e}",
                codec.label(),
                size(bytes.len() as u64)
            );
            Ok(Unpacked {
                bytes,
                note: Some(note),
            })
        }
    }
}

/// Decompresses up to `limit` bytes of the file at `origin` (`None`: copies
/// it as it is). Returns them, why decoding stopped early, if it did, and
/// the decoder's own result. Only opening the file is an error here.
pub(crate) fn decode(
    origin: &Origin,
    codec: Option<Codec>,
    limit: usize,
    cancel: &AtomicBool,
) -> io::Result<(Vec<u8>, Option<Stop>, io::Result<()>)> {
    let mut sink = Sink {
        buf: Vec::new(),
        limit,
        cancel,
        stop: None,
    };
    let mut r = BufReader::with_capacity(256 << 10, origin.reader()?);
    let result = match codec {
        None => io::copy(&mut r, &mut sink).map(drop),
        Some(Codec::Gzip | Codec::Bgzf) => {
            io::copy(&mut flate2::read::MultiGzDecoder::new(r), &mut sink).map(drop)
        }
        Some(Codec::Bzip2) => {
            io::copy(&mut bzip2::read::MultiBzDecoder::new(r), &mut sink).map(drop)
        }
        Some(Codec::Xz) => lzma_rs::xz_decompress(&mut r, &mut sink).map_err(|e| match e {
            lzma_rs::error::Error::IoError(e) => e,
            e => invalid(format!("{e:?}")),
        }),
        Some(Codec::Zstd) => zstd(&mut r, &mut sink),
    };
    Ok((sink.buf, sink.stop, result))
}

/// Every zstd frame in turn, passing over skippable ones.
fn zstd(r: &mut impl BufRead, out: &mut impl Write) -> io::Result<()> {
    use ruzstd::decoding::StreamingDecoder;
    use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
    while !r.fill_buf()?.is_empty() {
        match StreamingDecoder::new(&mut *r) {
            Ok(mut d) => {
                io::copy(&mut d, out)?;
            }
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                length,
                ..
            })) => {
                io::copy(&mut r.take(length.into()), &mut io::sink())?;
            }
            Err(e) => return Err(invalid(e.to_string())),
        }
    }
    Ok(())
}

/// A size for messages: "4232 bytes", "1.2M".
pub fn size(n: u64) -> String {
    let h = crate::browser::human_size(n);
    if h.ends_with(|c: char| c.is_ascii_digit()) {
        format!("{h} bytes")
    } else {
        h
    }
}

/// Why `decode` stopped before the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Full,
    Canceled,
}

/// Collects decompressed bytes until full or canceled. It stops the
/// decoder with an `Other` error, not `Interrupted`, which `io::copy`
/// would retry.
struct Sink<'a> {
    buf: Vec<u8>,
    limit: usize,
    cancel: &'a AtomicBool,
    stop: Option<Stop>,
}

impl Write for Sink<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.cancel.load(Relaxed) {
            self.stop = Some(Stop::Canceled);
        } else if self.buf.len() >= self.limit && !b.is_empty() {
            self.stop = Some(Stop::Full);
        }
        if self.stop.is_some() {
            return Err(io::Error::other("stopped"));
        }
        let n = b.len().min(self.limit - self.buf.len());
        self.buf.extend_from_slice(&b[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const TEXT: &[u8] = b"##fileformat=VCFv4.2\n#CHROM\tPOS\nchr1\t100\nchr2\t200\n";

    fn gzip(b: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    /// One BGZF block: gzip with the `BC` extra subfield giving its size.
    fn bgzf_block(b: &[u8]) -> Vec<u8> {
        crate::bgzf::tests::block(b)
    }

    fn bzip2(b: &[u8]) -> Vec<u8> {
        let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    fn xz(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        lzma_rs::xz_compress(&mut &b[..], &mut out).unwrap();
        out
    }

    /// A zstd frame of raw (uncompressed) blocks, which ruzstd can read; it
    /// has no encoder of its own in the default features.
    fn zstd_raw(b: &[u8]) -> Vec<u8> {
        // Single segment, 4-byte content size.
        let mut v = vec![0x28, 0xb5, 0x2f, 0xfd, 0b1010_0000];
        v.extend_from_slice(&(b.len() as u32).to_le_bytes());
        let chunks: Vec<&[u8]> = if b.is_empty() {
            vec![b]
        } else {
            b.chunks(1000).collect()
        };
        for (i, c) in chunks.iter().enumerate() {
            let last = u32::from(i + 1 == chunks.len());
            let header = last | ((c.len() as u32) << 3); // raw block type 0
            v.extend_from_slice(&header.to_le_bytes()[..3]);
            v.extend_from_slice(c);
        }
        v
    }

    fn skippable(n: usize) -> Vec<u8> {
        let mut v = vec![0x50, 0x2a, 0x4d, 0x18];
        v.extend_from_slice(&(n as u32).to_le_bytes());
        v.extend(std::iter::repeat_n(0xee, n));
        v
    }

    fn run(packed: Vec<u8>, limit: usize) -> io::Result<Unpacked> {
        let codec = detect(&packed).expect("recognized");
        unpack(
            &Origin::Bytes(Arc::from(packed)),
            codec,
            limit,
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn recognizes_each_codec_by_its_magic() {
        assert_eq!(detect(&gzip(TEXT)), Some(Codec::Gzip));
        assert_eq!(detect(&bgzf_block(TEXT)), Some(Codec::Bgzf));
        assert_eq!(detect(&bzip2(TEXT)), Some(Codec::Bzip2));
        assert_eq!(
            detect(&bzip2(b"")),
            Some(Codec::Bzip2),
            "an empty bzip2 stream"
        );
        assert_eq!(detect(&xz(TEXT)), Some(Codec::Xz));
        assert_eq!(detect(&zstd_raw(TEXT)), Some(Codec::Zstd));
        assert_eq!(detect(&skippable(3)), Some(Codec::Zstd));
        assert_eq!(detect(TEXT), None);
        assert_eq!(
            detect(b"BZh9 is just text here\n"),
            None,
            "BZh alone isn't enough"
        );
        assert_eq!(detect(b""), None);
    }

    #[test]
    fn decompresses_each_codec() {
        let mut bgzf = bgzf_block(&TEXT[..20]);
        bgzf.extend(bgzf_block(&TEXT[20..]));
        bgzf.extend(bgzf_block(b"")); // the end-of-file block
        let mut zstd = skippable(5);
        zstd.extend(zstd_raw(&TEXT[..10]));
        zstd.extend(skippable(0));
        zstd.extend(zstd_raw(&TEXT[10..]));
        for packed in [gzip(TEXT), bgzf, bzip2(TEXT), xz(TEXT), zstd] {
            let codec = detect(&packed);
            let u = run(packed, MAX_OUTPUT).unwrap();
            assert_eq!(u.bytes, TEXT, "{codec:?}");
            assert_eq!(u.note, None, "{codec:?}");
        }
    }

    #[test]
    fn concatenated_gzip_members_are_all_read() {
        let mut two = gzip(b"one\n");
        two.extend(gzip(b"two\n"));
        assert_eq!(run(two, MAX_OUTPUT).unwrap().bytes, b"one\ntwo\n");
    }

    #[test]
    fn too_large_keeps_whole_lines_from_the_start() {
        let big: Vec<u8> = (0..1000)
            .flat_map(|i| format!("line {i}\n").into_bytes())
            .collect();
        let u = run(gzip(&big), 100).unwrap();
        assert!(big.starts_with(&u.bytes));
        assert!(u.bytes.len() <= 100 && u.bytes.ends_with(b"\n"));
        assert!(u.note.unwrap().starts_with("Showing the first"));
        // Exactly at the limit isn't too large.
        let u = run(gzip(TEXT), TEXT.len()).unwrap();
        assert_eq!((u.bytes.as_slice(), u.note), (TEXT, None));
    }

    #[test]
    fn cut_short_data_shows_what_was_decompressed() {
        let big: Vec<u8> = (0..20_000)
            .flat_map(|i| format!("row {i}\n").into_bytes())
            .collect();
        let packed = gzip(&big);
        let u = run(packed[..packed.len() / 2].to_vec(), MAX_OUTPUT).unwrap();
        assert!(!u.bytes.is_empty() && big.starts_with(&u.bytes));
        assert!(u.note.unwrap().contains("damaged or cut short"));
        // Nothing usable at all is an error.
        assert!(run(vec![0x1f, 0x8b, 8, 0, 0], MAX_OUTPUT).is_err());
    }

    #[test]
    fn canceling_stops_with_interrupted() {
        let packed = gzip(&vec![b'x'; 1 << 20]);
        let e = unpack(
            &Origin::Bytes(Arc::from(packed)),
            Codec::Gzip,
            MAX_OUTPUT,
            &AtomicBool::new(true),
        )
        .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
    }
}
