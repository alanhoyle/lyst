//! A sound file's waveform: how loud it is from start to end, drawn above
//! its metadata table, in the viewer and the browser's preview pane.
//!
//! The file is decoded by symphonia on a thread of its own ([`Waveform`]),
//! and the picture fills in from the left meanwhile. Only the peak and RMS
//! level of each small block of it are kept, so a resize redraws it without
//! decoding again. Blocks are merged in pairs when there get to be many, so
//! a sound of any length takes the same little memory.
//!
//! It's always drawn with half blocks, even where the terminal can show
//! real pictures: an overview needs no more.

use crate::archive::{Origin, ReadSeek};
use crate::picture::Pixel;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::errors::Error;
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::probe::Hint;

/// Samples (of each channel) in a block at first: few enough that a sound
/// under a second long still fills a wide screen.
const FIRST_BLOCK: u64 = 32;

/// The most blocks kept: more than any terminal has columns.
const MAX_BLOCKS: usize = 8192;

/// The level counted as full scale, where a sound may have been clipped:
/// the top step of 16-bit sound is a hair under 1.
const FULL_SCALE: f32 = 0.9999;

/// The biggest file whose waveform the browser's preview shows.
pub const PREVIEW_MAX: u64 = 200 << 20;

/// How often the picture is drawn again while it fills in.
const REDRAW: Duration = Duration::from_millis(100);

const RMS: [u8; 3] = [110, 200, 240];
const PEAK: [u8; 3] = [80, 125, 155];
const CLIPPED: [u8; 3] = [230, 60, 50];
const PLAYHEAD: [u8; 3] = [240, 190, 60];

/// How many of the text area's `rows` the waveform takes, leaving the rest to
/// the table; none in a short or narrow one. The spectrogram and the analyzer
/// take the same, so nothing moves when the view changes. A preview has only
/// the waveform, and leaves most of its rows to the table.
pub fn rows_for(cols: usize, rows: usize, preview: bool) -> usize {
    match preview {
        _ if rows < 10 || cols < 10 => 0,
        true => (rows / 3).min(12),
        false => (rows * 3 / 5).min(40),
    }
}

/// The level of a stretch of sound, from 0 to 1, in its loudest channel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Block {
    peak: f32,
    /// The mean of the samples' squares; its root is the RMS level.
    square: f32,
}

/// What's decoded so far.
struct Levels {
    blocks: Vec<Block>,
    /// Frames (a sample of each channel) in a block.
    size: u64,
    /// Frames decoded.
    frames: u64,
    /// Frames in the whole file, if it says.
    expected: Option<u64>,
    /// Frames a second, once known.
    rate: Option<u32>,
    /// The block being filled: its frames, peak, and each channel's sum of
    /// squares.
    part: (u64, f32, Vec<f64>),
}

impl Levels {
    fn new() -> Levels {
        Levels {
            blocks: Vec::new(),
            size: FIRST_BLOCK,
            frames: 0,
            expected: None,
            rate: None,
            part: (0, 0.0, Vec::new()),
        }
    }

    /// Adds sound, its `channels` interleaved.
    fn add(&mut self, samples: &[f32], channels: usize) {
        if self.part.2.len() != channels {
            self.end_block();
            self.part.2 = vec![0.0; channels];
        }
        for frame in samples.chunks_exact(channels) {
            for (&s, sum) in frame.iter().zip(&mut self.part.2) {
                // Floating-point files can hold anything.
                let s = if s.is_finite() { s } else { 0.0 };
                self.part.1 = self.part.1.max(s.abs());
                *sum += f64::from(s) * f64::from(s);
            }
            self.part.0 += 1;
            self.frames += 1;
            if self.part.0 == self.size {
                self.end_block();
            }
        }
    }

    fn end_block(&mut self) {
        let (n, peak, sums) = &mut self.part;
        if *n == 0 {
            return;
        }
        let loudest = sums.iter().copied().fold(0.0, f64::max);
        self.blocks.push(Block {
            peak: *peak,
            square: (loudest / *n as f64) as f32,
        });
        (*n, *peak) = (0, 0.0);
        sums.fill(0.0);
        if self.blocks.len() == MAX_BLOCKS {
            self.blocks = self.blocks.chunks(2).map(merge).collect();
            self.size *= 2;
        }
    }

    /// The level of column `x` of `cols`, when the whole sound is `total`
    /// frames. None where it isn't decoded yet.
    fn column(&self, x: usize, cols: usize, total: u64) -> Option<Block> {
        let at = |x: usize| x as f64 * total as f64 / self.size as f64 / cols as f64;
        let start = at(x) as usize;
        let end = (at(x + 1).ceil() as usize).clamp(start + 1, self.blocks.len().max(start + 1));
        self.blocks.get(start..end).map(merge)
    }
}

/// The level of several blocks together.
fn merge(blocks: &[Block]) -> Block {
    Block {
        peak: blocks.iter().map(|b| b.peak).fold(0.0, f32::max),
        square: blocks.iter().map(|b| b.square).sum::<f32>() / blocks.len().max(1) as f32,
    }
}

/// What the decoding thread and the screen share.
struct Shared {
    levels: Mutex<Levels>,
    /// How far into the file's bytes it has read, for sounds that don't
    /// say how long they are.
    pos: AtomicU64,
    len: u64,
    done: AtomicBool,
    cancel: AtomicBool,
}

impl Shared {
    fn levels(&self) -> MutexGuard<'_, Levels> {
        self.levels.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn done(&self) -> bool {
        self.done.load(Relaxed)
    }

    /// The frames in the whole sound, as far as is known.
    fn total(&self, levels: &Levels) -> u64 {
        if self.done() {
            return levels.frames;
        }
        // As the file says, or else judging by how much of it was read.
        let read = self.pos.load(Relaxed).clamp(1, self.len.max(1));
        let guess = levels.frames as f64 * self.len.max(1) as f64 / read as f64;
        levels.expected.unwrap_or(guess as u64).max(levels.frames)
    }
}

/// A sound file's waveform, being decoded or done. Dropping it stops the
/// decoding.
pub struct Waveform {
    shared: Arc<Shared>,
    origin: Origin,
    /// What was last drawn: when, and whether it was done then.
    shown: (Instant, bool),
}

impl Drop for Waveform {
    fn drop(&mut self) {
        self.shared.cancel.store(true, Relaxed);
    }
}

impl Waveform {
    /// Starts decoding the sound at `origin`, if it's one of the formats
    /// lyst decodes and no bigger than `max` bytes.
    pub fn start(origin: Origin, max: u64) -> Option<Waveform> {
        use crate::data::{Kind, media::What};
        if origin.len() > max {
            return None;
        }
        let ext = match crate::data::detect(&origin)? {
            Kind::Media(m) if m.what == What::Audio => match m.label {
                "MP3" => "mp3",
                "FLAC" => "flac",
                "Ogg" => "ogg",
                "WAV" => "wav",
                "M4A" => "m4a",
                "AAC" => "aac",
                _ => return None,
            },
            _ => return None,
        };
        let shared = Arc::new(Shared {
            levels: Mutex::new(Levels::new()),
            pos: AtomicU64::new(0),
            len: origin.len(),
            done: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        let (s, from) = (shared.clone(), origin.clone());
        std::thread::Builder::new()
            .name("waveform".into())
            .spawn(move || {
                // Whatever was decoded before an error is still shown; a
                // sound that can't be decoded at all has no waveform.
                let _ = crate::data::contained(|| {
                    decode(&from, ext, &s).map_err(|e| io::Error::other(e.to_string()))
                });
                s.levels().end_block();
                s.done.store(true, Relaxed);
            })
            .ok()?;
        Some(Waveform {
            shared,
            origin,
            shown: (Instant::now(), false),
        })
    }

    /// The sound file itself.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// How long the sound is; a guess until it's decoded, if the file
    /// doesn't say.
    pub fn duration(&self) -> Duration {
        let levels = self.shared.levels();
        let rate = levels
            .rate
            .filter(|&r| r > 0)
            .map_or(f64::INFINITY, f64::from);
        Duration::from_secs_f64(self.shared.total(&levels) as f64 / rate)
    }

    /// Whether it's still being decoded.
    pub fn decoding(&self) -> bool {
        !self.shared.done()
    }

    /// Whether the last of it has been noticed by `tick`.
    pub fn settled(&self) -> bool {
        self.shown.1
    }

    /// Whether there's nothing to show: the sound couldn't be decoded.
    pub fn failed(&self) -> bool {
        self.shared.done() && self.shared.levels().blocks.is_empty()
    }

    /// Whether it's time to draw it again: more is decoded, or all of it.
    pub fn tick(&mut self) -> bool {
        let done = self.shared.done();
        let due = !self.shown.1 && (done || self.shown.0.elapsed() >= REDRAW);
        if due {
            self.shown = (Instant::now(), done);
        }
        due
    }

    /// The picture, `cols` × `rows` cells: each column's peak and RMS
    /// level, mirrored about the middle, red where it reaches full scale.
    /// What isn't decoded yet is left out. A line down column `playhead`
    /// marks where it's playing.
    pub fn picture(
        &self,
        cols: usize,
        rows: usize,
        playhead: Option<usize>,
    ) -> Vec<Vec<(Pixel, Pixel)>> {
        let levels = self.shared.levels();
        let mut picture = draw(&levels, cols, rows, self.shared.total(&levels));
        if let Some(x) = playhead {
            for cell in picture.iter_mut().filter_map(|r| r.get_mut(x)) {
                *cell = (Some(PLAYHEAD), Some(PLAYHEAD));
            }
        }
        picture
    }
}

fn draw(levels: &Levels, cols: usize, rows: usize, total: u64) -> Vec<Vec<(Pixel, Pixel)>> {
    let columns: Vec<Option<(usize, usize, bool)>> = (0..cols)
        .map(|x| {
            let b = levels.column(x, cols, total)?;
            // Each half is `rows` pixels high. Silence is a thin line.
            let height = |level: f32| (level.min(1.0) * rows as f32).round() as usize;
            let peak = height(b.peak).max(1);
            Some((
                peak,
                height(b.square.sqrt()).min(peak),
                b.peak >= FULL_SCALE,
            ))
        })
        .collect();
    // The pixel `d` away from the middle, above or below it.
    let pixel = |x: usize, d: usize| -> Pixel {
        let (peak, rms, clipped) = columns[x]?;
        match d {
            d if d >= peak => None,
            d if clipped && (d >= rms || d + 1 == peak) => Some(CLIPPED),
            d if d < rms => Some(RMS),
            _ => Some(PEAK),
        }
    };
    let away = |y: usize| if y < rows { rows - 1 - y } else { y - rows };
    (0..rows)
        .map(|r| {
            (0..cols)
                .map(|x| (pixel(x, away(2 * r)), pixel(x, away(2 * r + 1))))
                .collect()
        })
        .collect()
}

/// Decodes the sound into `shared`, until its end, an error or a cancel.
fn decode(origin: &Origin, ext: &str, shared: &Arc<Shared>) -> Result<(), Error> {
    let source = Source {
        inner: Reader::new(origin)?,
        pos: 0,
        shared: shared.clone(),
    };
    let stream = MediaSourceStream::new(Box::new(source), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe().format(
        &hint,
        stream,
        &Default::default(),
        &Default::default(),
    )?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or(Error::Unsupported("no sound track"))?;
    let id = track.id;
    {
        let mut levels = shared.levels();
        (levels.expected, levels.rate) =
            (track.codec_params.n_frames, track.codec_params.sample_rate);
    }
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
    let mut buffer: Option<SampleBuffer<f32>> = None;
    while !shared.cancel.load(Relaxed) {
        // The end of the file is an error too.
        let packet = format.next_packet()?;
        if packet.track_id() != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // A damaged packet: the next may be fine.
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(e),
        };
        let (spec, capacity) = (*decoded.spec(), decoded.capacity() as u64);
        let channels = spec.channels.count();
        if channels == 0 {
            continue;
        }
        let samples = capacity as usize * channels;
        let buf = match &mut buffer {
            Some(b) if b.capacity() >= samples => b,
            b => b.insert(SampleBuffer::new(capacity, spec)),
        };
        buf.copy_interleaved_ref(decoded);
        let mut levels = shared.levels();
        levels.rate = Some(spec.rate);
        levels.add(buf.samples(), channels);
    }
    Ok(())
}

/// Reads a sound file for symphonia, which asks for `Sync`: that's all the
/// mutex is for, as it's never shared.
pub struct Reader(Mutex<Box<dyn ReadSeek>>);

impl Reader {
    pub fn new(origin: &Origin) -> io::Result<Reader> {
        Ok(Reader(Mutex::new(origin.owned_reader()?)))
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .read(buf)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .seek(to)
    }
}

/// The file as it's decoded, noting how far that has got.
struct Source {
    inner: Reader,
    pos: u64,
    shared: Arc<Shared>,
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.shared.cancel.load(Relaxed) {
            return Err(io::Error::other("canceled"));
        }
        let n = self.inner.read(buf)?;
        self.pos += n as u64;
        self.shared.pos.store(self.pos, Relaxed);
        Ok(n)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = self.inner.seek(to)?;
        Ok(self.pos)
    }
}

impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.shared.len)
    }
}

/// A 16-bit WAV file at 8 kHz of `samples`, its `channels` interleaved.
#[cfg(test)]
pub fn wav(samples: &[i16], channels: u16) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut v = b"RIFF".to_vec();
    v.extend((36 + data).to_le_bytes());
    v.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    v.extend(channels.to_le_bytes());
    v.extend(8000u32.to_le_bytes());
    v.extend((16000 * u32::from(channels)).to_le_bytes());
    v.extend((2 * channels).to_le_bytes());
    v.extend(16u16.to_le_bytes());
    v.extend(b"data");
    v.extend(data.to_le_bytes());
    v.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The waveform of a file's bytes, once it's all decoded.
    fn waveform(bytes: Vec<u8>) -> Waveform {
        let w = Waveform::start(Origin::Bytes(bytes.into()), u64::MAX).expect("a sound file");
        let give_up = Instant::now() + Duration::from_secs(20);
        while w.decoding() {
            assert!(Instant::now() < give_up, "still decoding");
            std::thread::sleep(Duration::from_millis(2));
        }
        w
    }

    fn sine(n: usize, level: f64) -> Vec<i16> {
        (0..n)
            .map(|i| ((i as f64 * 0.345).sin() * level * 32767.0) as i16)
            .collect()
    }

    fn sample(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("samples")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn levels_are_a_tone_s_peak_and_rms() {
        // Half a second each of a tone at half scale, silence, and a
        // square wave at full scale.
        let mut s = sine(4000, 0.5);
        s.extend([0; 4000]);
        s.extend((0..4000).map(|i| if i / 10 % 2 == 0 { i16::MAX } else { i16::MIN }));
        let w = waveform(wav(&s, 1));
        let levels = w.shared.levels();
        assert_eq!((levels.frames, levels.expected), (12000, Some(12000)));
        let column = |x| levels.column(x, 12, 12000).unwrap();
        let tone = column(1);
        assert!(
            (tone.peak - 0.5).abs() < 0.01 && (tone.square.sqrt() - 0.3536).abs() < 0.01,
            "{tone:?}"
        );
        assert_eq!(column(5), Block::default());
        assert!(column(10).peak >= FULL_SCALE && column(10).square > 0.99);
        drop(levels);

        // Half the height for the tone, a line for silence, and red at the
        // square wave's edges.
        assert_eq!(w.duration(), Duration::from_millis(1500));
        let p = w.picture(12, 8, None);
        assert_eq!((p.len(), p[0].len()), (8, 12));
        let pixels = |x: usize| -> Vec<Pixel> { p.iter().flat_map(|r| [r[x].0, r[x].1]).collect() };
        let tone = pixels(1);
        assert_eq!(tone.iter().filter(|p| p.is_some()).count(), 8);
        assert_eq!(
            (tone[3], tone[4], tone[7], tone[8], tone[12]),
            (None, Some(PEAK), Some(RMS), Some(RMS), None)
        );
        let silence = pixels(5);
        assert_eq!(silence.iter().filter(|p| p.is_some()).count(), 2);
        assert_eq!((silence[7], silence[8]), (Some(PEAK), Some(PEAK)));
        let square = pixels(10);
        assert_eq!(
            (square[0], square[1], square[15]),
            (Some(CLIPPED), Some(RMS), Some(CLIPPED))
        );
        // The playhead runs from top to bottom, and only there.
        let q = w.picture(12, 8, Some(5));
        assert!(q.iter().all(|r| r[5] == (Some(PLAYHEAD), Some(PLAYHEAD))));
        assert!(
            q.iter()
                .zip(&p)
                .all(|(a, b)| a[..5] == b[..5] && a[6..] == b[6..])
        );
    }

    #[test]
    fn stereo_shows_the_louder_channel() {
        let quiet = sine(4000, 0.1);
        let loud = sine(4000, 0.8);
        let both: Vec<i16> = quiet
            .iter()
            .zip(&loud)
            .flat_map(|(&a, &b)| [a, b])
            .collect();
        let w = waveform(wav(&both, 2));
        let levels = w.shared.levels();
        assert_eq!(levels.frames, 4000);
        let b = merge(&levels.blocks);
        assert!(
            (b.peak - 0.8).abs() < 0.01 && (b.square.sqrt() - 0.5657).abs() < 0.01,
            "{b:?}"
        );
    }

    #[test]
    fn long_sounds_keep_a_bounded_number_of_blocks() {
        let mut l = Levels::new();
        // Quiet, then loud from three quarters of the way.
        let n = FIRST_BLOCK as usize * MAX_BLOCKS * 5;
        for i in 0..n / 1000 {
            l.add(&[if i < n / 1000 * 3 / 4 { 0.25 } else { 0.75 }; 1000], 1);
        }
        l.end_block();
        assert!(l.blocks.len() < MAX_BLOCKS && l.size > FIRST_BLOCK);
        assert_eq!(l.column(70, 100, l.frames).unwrap().peak, 0.25);
        assert_eq!(l.column(80, 100, l.frames).unwrap().peak, 0.75);
        assert!((l.column(80, 100, l.frames).unwrap().square - 0.5625).abs() < 1e-4);
    }

    #[test]
    fn what_is_not_decoded_yet_is_blank() {
        let mut l = Levels::new();
        l.add(&[0.5; 1600], 1);
        // Half of it so far.
        let p = draw(&l, 20, 4, 3200);
        let filled: Vec<bool> = (0..20)
            .map(|x| p.iter().any(|r| r[x] != (None, None)))
            .collect();
        assert!(
            filled[..10].iter().all(|&f| f) && !filled[10..].iter().any(|&f| f),
            "{filled:?}"
        );
        // Nothing yet, and a sound with nothing in it.
        assert!(
            draw(&Levels::new(), 20, 4, 0)
                .iter()
                .flatten()
                .all(|&c| c == (None, None))
        );
    }

    #[test]
    fn the_samples_decode() {
        for name in ["tone.mp3", "tone.flac"] {
            let w = waveform(sample(name));
            assert!(!w.failed(), "{name}");
            let b = merge(&w.shared.levels().blocks);
            // ffmpeg's sine is an eighth of full scale.
            assert!((b.peak - 0.125).abs() < 0.01, "{name}: {b:?}");
        }
    }

    #[test]
    fn files_that_do_not_decode_have_no_waveform() {
        // Not a sound, and too big.
        assert!(Waveform::start(Origin::Bytes(sample("photo.jpg").into()), u64::MAX).is_none());
        assert!(Waveform::start(Origin::Bytes(sample("tone.mp3").into()), 100).is_none());
        // Nothing but the start of one.
        assert!(waveform(sample("tone.flac")[..200].to_vec()).failed());
        // Cut short: what's there is shown, over the whole width.
        let whole = wav(&sine(8000, 0.5), 1);
        let w = waveform(whole[..whole.len() / 2].to_vec());
        assert!(!w.failed() && w.picture(10, 4, None).iter().any(|r| r[9] != (None, None)));
    }
}
