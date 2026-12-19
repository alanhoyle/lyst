//! Blocked gzip (BGZF), as `bgzip` writes it for tabix and bcftools, read
//! a block at a time rather than decompressed whole.
//!
//! A BGZF file is a run of gzip members of at most 64 KB of text each. Every
//! member's header gives its compressed size (the `BC` extra field's BSIZE),
//! and its last four bytes give its decompressed size (ISIZE). Reading just
//! those, block after block, maps every decompressed offset to the block
//! holding it without decompressing anything; a block is then decompressed
//! only when something in it is read, and the last few are kept.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read};
use std::ops::Range;
use std::sync::Arc;

/// Decompressed blocks kept: 16 MB of text, at 64 KB a block.
const CACHED: usize = 256;

/// A block: where it starts in the compressed file and in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Block {
    packed: usize,
    plain: usize,
}

/// The compressed bytes: part or all of a memory-mapped file, or bytes in
/// memory (tests).
pub enum Packed {
    Mapped(memmap2::Mmap, Range<usize>),
    #[cfg(test)]
    Owned(Vec<u8>),
}

impl Packed {
    fn bytes(&self) -> &[u8] {
        match self {
            Packed::Mapped(m, r) => &m[r.clone()],
            #[cfg(test)]
            Packed::Owned(v) => v,
        }
    }
}

/// Blocks decompressed lately, by index, and the order they came in.
type Cache = (HashMap<usize, Arc<Vec<u8>>>, VecDeque<usize>);

/// A BGZF file, mapped block by block.
pub struct Bgzf {
    packed: Packed,
    /// Every block holding text, in order. Empty blocks (the end-of-file
    /// marker) are left out.
    blocks: Vec<Block>,
    /// The length of the text.
    len: usize,
    /// Why the text stops short, if it does: the file is cut short or
    /// damaged part way.
    pub note: Option<String>,
    /// Blocks decompressed lately.
    cache: RefCell<Cache>,
}

impl Bgzf {
    /// Maps the blocks of `packed`, asking `stop` (with how far it's got)
    /// every few thousand blocks. Fails if `stop` says to, or if `packed`
    /// doesn't start with a BGZF block.
    pub fn new(packed: Packed, stop: &mut dyn FnMut(usize) -> bool) -> io::Result<Bgzf> {
        let data = packed.bytes();
        let mut blocks = Vec::new();
        let mut len = 0;
        let mut at = 0;
        let mut note = None;
        while at < data.len() {
            let Some(size) = block_size(&data[at..]) else {
                if at == 0 {
                    return Err(crate::data::invalid("not a bgzip file"));
                }
                note = Some(format!(
                    "The bgzip data is damaged after {}",
                    crate::compress::size(len as u64)
                ));
                break;
            };
            let Some(trailer) = data.get(at + size - 4..at + size) else {
                note = Some(format!(
                    "The bgzip data is cut short after {}",
                    crate::compress::size(len as u64)
                ));
                break;
            };
            let plain = u32::from_le_bytes(trailer.try_into().expect("4 bytes")) as usize;
            if plain > 0 {
                blocks.push(Block {
                    packed: at,
                    plain: len,
                });
                len += plain;
            }
            at += size;
            if blocks.len() % 4096 == 0 && stop(at) {
                return Err(crate::archive::canceled());
            }
        }
        Ok(Bgzf {
            packed,
            blocks,
            len,
            note,
            cache: RefCell::new((HashMap::new(), VecDeque::new())),
        })
    }

    /// The length of the text.
    pub fn len(&self) -> usize {
        self.len
    }

    /// How many blocks hold text.
    pub fn blocks(&self) -> usize {
        self.blocks.len()
    }

    /// Bytes `range` of the text, cut to its length.
    pub fn read(&self, range: Range<usize>) -> Cow<'_, [u8]> {
        let end = range.end.min(self.len);
        let start = range.start.min(end);
        let mut out = Vec::with_capacity(end - start);
        let mut k = self
            .blocks
            .partition_point(|b| b.plain <= start)
            .saturating_sub(1);
        while out.len() < end - start {
            let b = self.blocks[k];
            let text = self.block(k, true);
            let from = (start + out.len()) - b.plain;
            let to = (end - b.plain).min(text.len());
            out.extend_from_slice(&text[from..to]);
            k += 1;
        }
        Cow::Owned(out)
    }

    /// The block holding byte `off` of the text: where it starts, and its
    /// text, kept if `keep`. None past the end.
    pub fn block_at(&self, off: usize, keep: bool) -> Option<(usize, Arc<Vec<u8>>)> {
        if off >= self.len {
            return None;
        }
        let k = self.blocks.partition_point(|b| b.plain <= off) - 1;
        Some((self.blocks[k].plain, self.block(k, keep)))
    }

    /// Writes all of the text to `out`, a block at a time.
    pub fn copy_to(&self, out: &mut impl io::Write) -> io::Result<()> {
        for k in 0..self.blocks.len() {
            out.write_all(&self.decompress(k))?;
        }
        Ok(())
    }

    /// Block `k`'s text, from the cache or decompressed, and kept if `keep`.
    fn block(&self, k: usize, keep: bool) -> Arc<Vec<u8>> {
        let mut cache = self.cache.borrow_mut();
        if let Some(b) = cache.0.get(&k) {
            return b.clone();
        }
        let text = Arc::new(self.decompress(k));
        if !keep {
            return text;
        }
        if cache.1.len() >= CACHED
            && let Some(old) = cache.1.pop_front()
        {
            cache.0.remove(&old);
        }
        cache.0.insert(k, text.clone());
        cache.1.push_back(k);
        text
    }

    /// Decompresses block `k`. A damaged block reads as `?`s, as many as
    /// it should have held, so the text after it stays where it is.
    fn decompress(&self, k: usize) -> Vec<u8> {
        let b = self.blocks[k];
        let want = self.blocks.get(k + 1).map_or(self.len, |n| n.plain) - b.plain;
        let data = &self.packed.bytes()[b.packed..];
        let size = block_size(data).expect("mapped when opened");
        let xlen = u16::from_le_bytes([data[10], data[11]]) as usize;
        let mut text = Vec::with_capacity(want);
        let ok = flate2::read::DeflateDecoder::new(&data[12 + xlen..size - 8])
            .read_to_end(&mut text)
            .is_ok();
        if !ok || text.len() != want {
            text = vec![b'?'; want];
        }
        text
    }
}

/// The size of the BGZF block at the start of `data`, header to trailer,
/// if it is one.
fn block_size(data: &[u8]) -> Option<usize> {
    // gzip, deflate, with extra fields.
    if data.len() < 18 || data[..3] != [0x1f, 0x8b, 8] || data[3] & 4 == 0 {
        return None;
    }
    let xlen = u16::from_le_bytes([data[10], data[11]]) as usize;
    let mut extra = data.get(12..12 + xlen)?;
    // The `BC` subfield holds the block's size less one.
    while extra.len() >= 4 {
        let len = u16::from_le_bytes([extra[2], extra[3]]) as usize;
        if extra[..2] == *b"BC" && len == 2 {
            let size = u16::from_le_bytes([*extra.get(4)?, *extra.get(5)?]) as usize + 1;
            return (size >= 12 + xlen + 8).then_some(size);
        }
        extra = extra.get(4 + len..)?;
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// One BGZF block holding `text`.
    pub(crate) fn block(text: &[u8]) -> Vec<u8> {
        let mut deflated =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        deflated.write_all(text).unwrap();
        let deflated = deflated.finish().unwrap();
        let bsize = (deflated.len() + 25) as u16;
        let mut v = vec![
            0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 0xff, 6, 0, b'B', b'C', 2, 0,
        ];
        v.extend_from_slice(&bsize.to_le_bytes());
        v.extend_from_slice(&deflated);
        let mut crc = flate2::Crc::new();
        crc.update(text);
        v.extend_from_slice(&crc.sum().to_le_bytes());
        v.extend_from_slice(&(text.len() as u32).to_le_bytes());
        v
    }

    /// The empty block `bgzip` ends a file with.
    pub(crate) const EOF: [u8; 28] = [
        0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 0xff, 6, 0, 0x42, 0x43, 2, 0, 0x1b, 0, 3, 0, 0, 0, 0, 0,
        0, 0, 0, 0,
    ];

    /// `text` as `bgzip` would write it, but in blocks of `size` bytes.
    pub(crate) fn bgzip(text: &[u8], size: usize) -> Vec<u8> {
        let mut v: Vec<u8> = text.chunks(size.max(1)).flat_map(block).collect();
        v.extend_from_slice(&EOF);
        v
    }

    fn open(packed: Vec<u8>) -> Bgzf {
        Bgzf::new(Packed::Owned(packed), &mut |_| false).unwrap()
    }

    #[test]
    fn blocks_are_mapped_without_decompressing() {
        let text = b"one\r\ntwo\nthree\nfour\n".repeat(50);
        let g = open(bgzip(&text, 7));
        assert_eq!(g.len(), text.len());
        assert_eq!(g.blocks(), text.len().div_ceil(7));
        assert!(g.note.is_none());
        assert!(g.cache.borrow().0.is_empty(), "nothing decompressed yet");
        // Every range reads as the text does, across block boundaries.
        for start in (0..text.len()).step_by(5) {
            for len in [0, 1, 6, 7, 8, 30] {
                assert_eq!(
                    &*g.read(start..start + len),
                    &text[start..(start + len).min(text.len())],
                    "{start}+{len}"
                );
            }
        }
        assert_eq!(&*g.read(text.len()..text.len() + 9), b"");
        // Blocks looked at in passing aren't kept.
        let kept = g.cache.borrow().0.len();
        g.cache.borrow_mut().0.clear();
        let (start, b) = g.block_at(10, false).unwrap();
        assert_eq!((start, &b[..]), (7, &text[7..14]));
        assert!(g.block_at(text.len(), true).is_none());
        assert!(kept > 0 && g.cache.borrow().0.is_empty());
        let mut out = Vec::new();
        g.copy_to(&mut out).unwrap();
        assert_eq!(out, text);
    }

    #[test]
    fn the_cache_keeps_the_last_blocks_read() {
        let text = vec![b'x'; 3 * CACHED];
        let g = open(bgzip(&text, 2));
        g.read(0..text.len());
        let cache = g.cache.borrow();
        assert_eq!((cache.0.len(), cache.1.len()), (CACHED, CACHED));
        assert!(cache.0.contains_key(&(g.blocks() - 1)) && !cache.0.contains_key(&0));
    }

    #[test]
    fn empty_and_damaged_files() {
        // Just the end-of-file block: no text.
        let g = open(EOF.to_vec());
        assert_eq!((g.len(), g.blocks()), (0, 0));
        assert_eq!(&*g.read(0..10), b"");

        // Plain gzip isn't BGZF.
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"text\n").unwrap();
        assert!(Bgzf::new(Packed::Owned(gz.finish().unwrap()), &mut |_| false).is_err());

        // Cut short: the whole blocks are read, with a note.
        let packed = bgzip(b"first\nsecond\n", 6);
        let g = open(packed[..block(b"first\n").len() + 20].to_vec());
        assert_eq!(&*g.read(0..100), b"first\n");
        assert!(
            g.note.as_deref().is_some_and(|n| n.contains("cut short")),
            "{:?}",
            g.note
        );

        // Garbage after a block.
        let mut packed = block(b"good\n");
        packed.extend_from_slice(b"not a block at all");
        let g = open(packed);
        assert_eq!(&*g.read(0..100), b"good\n");
        assert!(g.note.as_deref().is_some_and(|n| n.contains("damaged")));

        // A block whose data is damaged reads as ? marks of its length.
        let mut packed = bgzip(b"aaaa\nbbbb\ncccc\n", 5);
        let second = block(b"aaaa\n").len();
        packed[second + 18] ^= 0xff;
        packed[second + 19] ^= 0xff;
        let g = open(packed);
        assert_eq!(&*g.read(0..15), b"aaaa\n?????cccc\n");
    }

    #[test]
    fn mapping_can_be_stopped() {
        let packed = bgzip(&vec![b'x'; 10_000], 1);
        let mut asked = 0;
        let e = Bgzf::new(Packed::Owned(packed), &mut |_| {
            asked += 1;
            true
        });
        assert!(e.is_err_and(|e| e.kind() == io::ErrorKind::Interrupted));
        assert_eq!(asked, 1);
    }

    /// A real `bgzip` file against its text: `BGZF=file.gz PLAIN=file
    /// cargo test --release bgzf::tests::real -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_bgzip_files_read_as_their_text() {
        let (Ok(gz), Ok(plain)) = (std::env::var("BGZF"), std::env::var("PLAIN")) else {
            return;
        };
        let plain = std::fs::read(plain).unwrap();
        let t = std::time::Instant::now();
        let map = unsafe { memmap2::Mmap::map(&std::fs::File::open(gz).unwrap()).unwrap() };
        let len = map.len();
        let g = Bgzf::new(Packed::Mapped(map, 0..len), &mut |_| false).unwrap();
        eprintln!("mapped {} blocks in {:?}", g.blocks(), t.elapsed());
        assert_eq!(g.len(), plain.len());
        let t = std::time::Instant::now();
        let mut at = 0usize;
        for k in 0..1000 {
            at = (at * 31 + k * 7_919_993) % plain.len();
            assert_eq!(
                &*g.read(at..at + 200_000),
                &plain[at..(at + 200_000).min(plain.len())]
            );
        }
        eprintln!("1000 reads of 200 KB in {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let mut out = Vec::with_capacity(plain.len());
        g.copy_to(&mut out).unwrap();
        eprintln!("all decompressed in {:?}", t.elapsed());
        assert!(out == plain);

        // As a document: lines counted, and lines found all over.
        let t = std::time::Instant::now();
        let mut d = crate::doc::Document::from_bgzf("t.gz", g);
        eprintln!("first screen counted in {:?}", t.elapsed());
        while !d.index_for(std::time::Duration::from_millis(15)) {}
        eprintln!("all {} lines counted in {:?}", d.line_count(), t.elapsed());
        let t = std::time::Instant::now();
        let n = d.line_count();
        for k in 0..10_000 {
            let i = k * 7919 % n;
            let (start, text) = d.line(i);
            assert!(*text == plain[start..start + text.len()], "line {i}");
        }
        eprintln!("10,000 lines here and there in {:?}", t.elapsed());
    }
}
