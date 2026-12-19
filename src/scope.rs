//! What a sound looks like while it plays: a spectrogram, or an octave-band
//! analyzer like a stereo's, in place of its waveform.
//!
//! Both are made from the sound actually being played: the player copies
//! each sample into a [`Tap`], and a [`Scope`] takes 30 looks a second at
//! what's being heard. They're drawn as text (half and eighth blocks), not
//! as pictures: the resolution isn't needed, and 30 pictures a second are
//! more than terminals take.

use crate::picture::Pixel;
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{
    AtomicU32, AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release,
};
use std::time::{Duration, Instant};

/// What's shown above a sound's details while it plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum SoundView {
    #[default]
    Waveform,
    Spectrogram,
    Analyzer,
}

impl SoundView {
    pub fn next(self) -> SoundView {
        match self {
            SoundView::Waveform => SoundView::Spectrogram,
            SoundView::Spectrogram => SoundView::Analyzer,
            SoundView::Analyzer => SoundView::Waveform,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SoundView::Waveform => "Waveform",
            SoundView::Spectrogram => "Spectrogram",
            SoundView::Analyzer => "Octave-band analyzer",
        }
    }
}

/// Samples the tap holds: the window looked at, and what the device may
/// have taken ahead of being heard, with plenty to spare.
const RING: usize = 1 << 15;

/// The samples being played, all channels averaged: the newest `RING` of
/// them. The player's thread writes, the screen's reads, and neither ever
/// waits for the other. (A read that's overtaken gets some newer samples,
/// which shows as nothing worse than an odd column.)
pub struct Tap {
    ring: Box<[AtomicU32]>,
    /// Samples written since the start.
    written: AtomicU64,
    /// How many had been written at the last seek: what's before isn't
    /// part of what's heard now.
    start: AtomicU64,
    rate: AtomicU32,
    /// How far ahead of being heard they're written, in microseconds.
    delay: AtomicU64,
}

#[cfg_attr(
    not(any(feature = "sound", target_os = "macos", windows)),
    allow(dead_code)
)]
impl Tap {
    pub fn new() -> Arc<Tap> {
        Arc::new(Tap {
            ring: (0..RING).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicU64::new(0),
            start: AtomicU64::new(0),
            rate: AtomicU32::new(0),
            delay: AtomicU64::new(0),
        })
    }

    pub fn push(&self, sample: f32) {
        let n = self.written.load(Relaxed);
        self.ring[n as usize % RING].store(sample.to_bits(), Relaxed);
        self.written.store(n + 1, Release);
    }

    pub fn set_rate(&self, rate: u32) {
        self.rate.store(rate, Relaxed);
    }

    pub fn set_delay(&self, delay: Duration) {
        self.delay.store(delay.as_micros() as u64, Relaxed);
    }

    /// The sound goes on from somewhere else.
    pub fn sought(&self) {
        self.start.store(self.written.load(Relaxed), Release);
    }
}

impl Tap {
    /// The samples up to number `end`; silence where there are none.
    fn read(&self, end: u64, out: &mut [f32]) {
        let (written, start) = (self.written.load(Acquire), self.start.load(Acquire));
        let n = out.len() as u64;
        for (i, o) in (0..n).zip(out) {
            let at = (end + i)
                .checked_sub(n)
                .filter(|&at| at >= start && at < written);
            let s = at.map_or(0.0, |at| {
                f32::from_bits(self.ring[at as usize % RING].load(Relaxed))
            });
            *o = if s.is_finite() { s } else { 0.0 };
        }
    }
}

/// Looks a second.
const LOOKS: u32 = 30;
/// Samples looked at each time.
const WINDOW: usize = 4096;
/// The lowest frequency shown.
const LOWEST: f64 = 20.0;
/// The quietest the spectrogram shows, in decibels below full scale.
const QUIETEST: f64 = -80.0;
/// The bottom of the analyzer's scale.
const BOTTOM: f64 = -60.0;
/// Points kept of each look's spectrum, spaced evenly in pitch.
const POINTS: usize = 240;
/// Looks kept, and how many of them span the screen: ten seconds.
const KEPT: usize = 600;
const ACROSS: usize = 300;
/// How many looks the analyzer's peak markers stay put before they fall.
const HOLD: u32 = LOOKS;

/// The columns left of the spectrogram, for the frequencies.
const LABELS: usize = 5;
/// The columns left of the analyzer's bars, for its scale, and right of
/// them, for the overall level.
const SCALE: usize = 4;
const METER: usize = 6;

/// The octaves labelled.
const OCTAVES: [(f64, &str); 10] = [
    (31.25, "31"),
    (62.5, "63"),
    (125.0, "125"),
    (250.0, "250"),
    (500.0, "500"),
    (1000.0, "1k"),
    (2000.0, "2k"),
    (4000.0, "4k"),
    (8000.0, "8k"),
    (16000.0, "16k"),
];

/// A character of the analyzer and its color, or none for plain text.
pub type Inked = (char, Pixel);

/// A bar of the analyzer, in decibels: where it is, and its peak marker.
#[derive(Clone, Copy, Debug)]
struct Bar {
    level: f64,
    peak: f64,
    held: u32,
}

impl Bar {
    const EMPTY: Bar = Bar {
        level: f64::NEG_INFINITY,
        peak: f64::NEG_INFINITY,
        held: 0,
    };

    /// Rises at once, and falls slowly: the bar by a decibel a look, its
    /// marker too once it has held.
    fn follow(&mut self, level: f64, peak: f64) {
        self.level = level.max(self.level - 1.0);
        if peak >= self.peak {
            (self.peak, self.held) = (peak, 0);
        } else {
            self.held += 1;
            if self.held > HOLD {
                self.peak = (self.peak - 1.0).max(peak);
            }
        }
    }
}

/// Follows a tap, and draws what it hears.
pub struct Scope {
    tap: Arc<Tap>,
    fft: Arc<dyn RealToComplex<f32>>,
    hann: Vec<f32>,
    /// What a bin's squared size is multiplied by, so a sine at full scale
    /// adds up to 1 over its bins.
    unit: f64,
    rate: u32,
    start: u64,
    /// The sample being heard, as a clock: the device takes samples in
    /// bursts, which would show as jerks.
    heard: f64,
    clock: Instant,
    /// The sample the next look is at.
    next: f64,
    /// Each look's spectrum at `POINTS` pitches, from 0 (`QUIETEST` or
    /// less) to 255 (full scale).
    looks: VecDeque<Vec<u8>>,
    /// Looks taken since the start or the last seek.
    taken: usize,
    octaves: Vec<Bar>,
    thirds: Vec<Bar>,
    overall: Bar,
}

impl Scope {
    pub fn new(tap: Arc<Tap>) -> Scope {
        let hann: Vec<f32> = (0..WINDOW)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos())
            .collect();
        let squares: f64 = hann.iter().map(|&w| f64::from(w * w)).sum();
        Scope {
            tap,
            fft: RealFftPlanner::new().plan_fft_forward(WINDOW),
            hann,
            unit: 4.0 / (WINDOW as f64 * squares),
            rate: 0,
            start: 0,
            heard: 0.0,
            clock: Instant::now(),
            next: 0.0,
            looks: VecDeque::new(),
            taken: 0,
            octaves: Vec::new(),
            thirds: Vec::new(),
            overall: Bar::EMPTY,
        }
    }

    /// Looks at what's been heard up to `now`. True if there was anything
    /// new: there isn't while the sound is paused.
    pub fn advance(&mut self, now: Instant) -> bool {
        let (written, start) = (self.tap.written.load(Acquire), self.tap.start.load(Acquire));
        let rate = self.tap.rate.load(Relaxed);
        if rate == 0 {
            return false;
        }
        let delay = self.tap.delay.load(Relaxed) as f64 * f64::from(rate) / 1e6;
        let hop = f64::from(rate) / f64::from(LOOKS);
        if (rate, start) != (self.rate, self.start) || self.octaves.is_empty() {
            // A new sound, or a new place in it.
            let fresh = self.octaves.is_empty();
            (self.rate, self.start) = (rate, start);
            self.looks.clear();
            self.taken = 0;
            self.octaves = vec![Bar::EMPTY; bands(rate, 1).len()];
            self.thirds = vec![Bar::EMPTY; bands(rate, 3).len()];
            self.overall = Bar::EMPTY;
            // Turned on in the middle of it, or there from its start.
            self.heard = if fresh {
                written as f64 - delay
            } else {
                start as f64 - delay
            };
            self.next = self.heard + hop;
        } else {
            self.heard += now.saturating_duration_since(self.clock).as_secs_f64() * f64::from(rate);
        }
        self.clock = now;
        self.heard = self
            .heard
            .max(written as f64 - 2.0 * delay)
            .min(written as f64);
        if self.heard - self.next > 8.0 * hop {
            // Too far behind (a slow terminal): skip what was missed.
            self.next = self.heard - hop;
        }
        let mut new = false;
        while self.next <= self.heard {
            if self.next > start as f64 {
                self.look(self.next as u64);
                new = true;
            }
            self.next += hop;
        }
        new
    }

    /// Takes a look at the samples up to number `end`.
    fn look(&mut self, end: u64) {
        let mut samples = vec![0.0; WINDOW];
        self.tap.read(end, &mut samples);
        let recent = &samples[WINDOW - (self.rate / LOOKS).clamp(1, WINDOW as u32) as usize..];
        let peak = recent.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let square = recent.iter().map(|&s| f64::from(s * s)).sum::<f64>() / recent.len() as f64;
        // As bands are measured: a sine at full scale is 0 dB.
        self.overall
            .follow(decibels(2.0 * square), 2.0 * decibels(f64::from(peak)));

        for (s, w) in samples.iter_mut().zip(&self.hann) {
            *s *= w;
        }
        let mut bins = vec![Complex::default(); WINDOW / 2 + 1];
        if self.fft.process(&mut samples, &mut bins).is_err() {
            return; // only for buffers of the wrong size
        }
        let power: Vec<f64> = bins
            .iter()
            .map(|c| f64::from(c.norm_sqr()) * self.unit)
            .collect();
        let width = f64::from(self.rate) / WINDOW as f64;
        for (bars, per) in [(&mut self.octaves, 1), (&mut self.thirds, 3)] {
            for (bar, (center, _)) in bars.iter_mut().zip(bands(self.rate, per)) {
                let half = 2f64.powf(0.5 / f64::from(per));
                let level = decibels(between(&power, width, center / half, center * half));
                bar.follow(level, level);
            }
        }
        self.looks
            .push_back((0..POINTS).map(|i| self.point(&power, width, i)).collect());
        if self.looks.len() > KEPT {
            self.looks.pop_front();
        }
        self.taken += 1;
    }

    /// The frequency a share `at` of the way up the spectrogram.
    fn pitch(&self, at: f64) -> f64 {
        LOWEST * (f64::from(self.rate) / 2.0 / LOWEST).powf(at)
    }

    /// The loudness at point `i` of a spectrum: its loudest bin, or what's
    /// between two where they're further apart than points.
    fn point(&self, power: &[f64], width: f64, i: usize) -> u8 {
        let [lo, hi] = [i, i + 1].map(|i| self.pitch(i as f64 / POINTS as f64) / width);
        let (first, last) = (lo.ceil() as usize, (hi.ceil() as usize).min(power.len()));
        let p = if first < last {
            power[first..last].iter().copied().fold(0.0, f64::max)
        } else {
            let at = (lo + hi) / 2.0;
            let bin = |i: usize| power.get(i).copied().unwrap_or(0.0);
            let (below, part) = (at as usize, at.fract());
            bin(below) * (1.0 - part) + bin(below + 1) * part
        };
        // A sine's strongest bin holds two thirds of it.
        ((1.0 - decibels(p * 1.5) / QUIETEST).clamp(0.0, 1.0) * 255.0).round() as u8
    }

    /// The spectrogram, `cols` × `rows` cells: each row's frequency, if
    /// it's one to label, and its pixels, the newest at the right.
    pub fn spectrogram(&self, cols: usize, rows: usize) -> Vec<(String, Vec<(Pixel, Pixel)>)> {
        let width = cols.saturating_sub(LABELS);
        // Whole looks to a column, and always the same ones, so columns
        // move without changing.
        let each = ((ACROSS as f64 / width.max(1) as f64).round() as usize).max(1);
        let newest = self.taken.saturating_sub(1) / each;
        let oldest = self.taken - self.looks.len();
        let columns: Vec<Option<Vec<u8>>> = (0..width)
            .map(|x| {
                let first = (newest + x + 1).checked_sub(width)? * each;
                let looks = first.max(oldest)..(first + each).min(self.taken);
                let mut loudest = vec![0; POINTS];
                for l in looks.clone() {
                    for (a, &b) in loudest.iter_mut().zip(&self.looks[l - oldest]) {
                        *a = b.max(*a);
                    }
                }
                (!looks.is_empty()).then_some(loudest)
            })
            .collect();
        let pixel = |x: usize, y: usize| -> Pixel {
            let up = 2 * rows - 1 - y;
            let from = up * POINTS / (2 * rows);
            let to = ((up + 1) * POINTS / (2 * rows)).max(from + 1);
            heat(columns[x].as_ref()?[from..to].iter().copied().max()?)
        };
        (0..rows)
            .map(|r| {
                let [hi, lo] = [r, r + 1].map(|r| self.pitch(1.0 - r as f64 / rows as f64));
                let label = OCTAVES
                    .iter()
                    .rev()
                    .find(|(f, _)| self.rate > 0 && (lo..hi).contains(f))
                    .map_or("", |(_, l)| l);
                (
                    format!("{label:>4} "),
                    (0..width)
                        .map(|x| (pixel(x, 2 * r), pixel(x, 2 * r + 1)))
                        .collect(),
                )
            })
            .collect()
    }

    /// The analyzer, `cols` × `rows` characters: bars for octaves, or for
    /// their thirds (`per` 3, or when it's not said and they fit), with the
    /// overall level at the right.
    pub fn analyzer(&self, cols: usize, rows: usize, per: Option<u8>) -> Vec<Vec<Inked>> {
        let mut out = vec![vec![(' ', None); cols]; rows];
        let room = cols.saturating_sub(SCALE + METER);
        if rows < 2 || room < self.octaves.len().max(1) {
            return out;
        }
        let high = rows - 1;
        let text = |out: &mut Vec<Vec<Inked>>, x: usize, y: usize, s: &str| {
            for (cell, c) in out[y].iter_mut().skip(x).zip(s.chars()) {
                *cell = (c, None);
            }
        };
        for d in [0, -20, -40, -60] {
            let y = (f64::from(d) / BOTTOM * high as f64).round() as usize;
            text(&mut out, 0, y.min(high - 1), &format!("{d:>3}"));
        }

        // Eighths of a character up the scale.
        let height =
            |db: f64| ((1.0 - db / BOTTOM).clamp(0.0, 1.0) * (high * 8) as f64).round() as usize;
        let bar = |out: &mut Vec<Vec<Inked>>, b: &Bar, x: usize, width: usize| {
            let (level, peak) = (height(b.level), height(b.peak));
            for up in 0..high {
                let c = match level.saturating_sub(up * 8) {
                    0 if peak > 0 && (peak - 1) / 8 == up => '─',
                    0 => continue,
                    n => ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][n.min(8) - 1],
                };
                let color = match BOTTOM * (1.0 - (up + 1) as f64 / high as f64) {
                    d if d > -6.0 => [230, 70, 60],
                    d if d > -20.0 => [225, 190, 70],
                    _ => [80, 190, 110],
                };
                for cell in out[high - 1 - up].iter_mut().skip(x).take(width) {
                    *cell = (c, Some(color));
                }
            }
        };

        let n = self.thirds.len();
        let per = if per.map_or(room >= 2 * n, |p| p == 3 && room >= n) {
            3
        } else {
            1
        };
        let bars = if per == 3 {
            &self.thirds
        } else {
            &self.octaves
        };
        let slot = room / bars.len().max(1);
        let left = SCALE + (room - slot * bars.len()) / 2;
        let mut free = 0;
        for (i, (b, (_, label))) in bars.iter().zip(bands(self.rate, per)).enumerate() {
            let x = left + i * slot;
            bar(&mut out, b, x, (slot - 1).max(1));
            if !label.is_empty() && x >= free && x + label.len() <= cols - METER {
                text(&mut out, x, high, label);
                free = x + label.len() + 1;
            }
        }
        if !bars.is_empty() {
            bar(&mut out, &self.overall, cols - METER + 2, 3);
            text(&mut out, cols - METER + 2, high, "all");
        }
        out
    }
}

/// The bands of a sound of this sample rate, `per` to an octave: their
/// center frequencies, the ISO ones, and the labels of the octaves'.
fn bands(rate: u32, per: u8) -> Vec<(f64, &'static str)> {
    let (first, last) = if per == 3 { (-17, 13) } else { (-5, 4) };
    (first..=last)
        .map(|i| {
            let center = 1000.0 * 2f64.powf(f64::from(i) / f64::from(per));
            let label = OCTAVES
                .iter()
                .find(|(f, _)| (f / center - 1.0).abs() < 0.01)
                .map_or("", |(_, l)| *l);
            (center, label)
        })
        .filter(|(center, _)| *center < f64::from(rate) / 2.0)
        .collect()
}

/// The power between two frequencies, of bins `width` apart. A bin that's
/// partly between them counts in part.
fn between(power: &[f64], width: f64, lo: f64, hi: f64) -> f64 {
    let (lo, hi) = (lo / width, hi / width);
    let first = (lo - 0.5).ceil().max(0.0) as usize;
    (first.saturating_sub(1)..power.len())
        .take_while(|&i| i as f64 - 0.5 < hi)
        .map(|i| power[i] * ((i as f64 + 0.5).min(hi) - (i as f64 - 0.5).max(lo)).max(0.0))
        .sum()
}

fn decibels(power: f64) -> f64 {
    10.0 * power.max(1e-12).log10()
}

/// The color of a loudness: from the background through purple, blue and
/// green to bright yellow, as evenly as they look (viridis).
fn heat(loudness: u8) -> Pixel {
    const STOPS: [[u8; 3]; 5] = [
        [68, 1, 84],
        [59, 82, 139],
        [33, 145, 140],
        [94, 201, 98],
        [253, 231, 37],
    ];
    if loudness == 0 {
        return None;
    }
    let at = f64::from(loudness) / 255.0 * 4.0;
    let i = (at as usize).min(3);
    let part = at - i as f64;
    Some(std::array::from_fn(|c| {
        (f64::from(STOPS[i][c]) * (1.0 - part) + f64::from(STOPS[i + 1][c]) * part).round() as u8
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    /// A scope that has heard `samples`.
    fn scope(samples: impl Iterator<Item = f32>) -> Scope {
        let tap = Tap::new();
        tap.set_rate(RATE);
        let mut s = Scope::new(tap.clone());
        s.advance(Instant::now());
        for (i, v) in samples.enumerate() {
            tap.push(v);
            if i % 1000 == 999 {
                s.advance(Instant::now());
            }
        }
        s
    }

    fn sine(hz: f64, level: f64, n: usize) -> impl Iterator<Item = f32> {
        (0..n).map(move |i| {
            (level * (std::f64::consts::TAU * hz * i as f64 / f64::from(RATE)).sin()) as f32
        })
    }

    fn loudest(bars: &[Bar]) -> usize {
        (0..bars.len())
            .max_by(|&a, &b| bars[a].level.total_cmp(&bars[b].level))
            .unwrap()
    }

    #[test]
    fn bands_have_the_iso_centers() {
        let centers = |per| {
            bands(48_000, per)
                .into_iter()
                .map(|b| b.0)
                .collect::<Vec<f64>>()
        };
        let near = |got: &[f64], iso: &[f64]| {
            assert_eq!(got.len(), iso.len());
            for (g, i) in got.iter().zip(iso) {
                assert!((g / i - 1.0).abs() < 0.02, "{g} is not {i}");
            }
        };
        near(
            &centers(1),
            &[31.5, 63.0, 125.0, 250.0, 500.0, 1e3, 2e3, 4e3, 8e3, 16e3],
        );
        near(
            &centers(3),
            &[
                20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0,
                400.0, 500.0, 630.0, 800.0, 1e3, 1250.0, 1600.0, 2e3, 2500.0, 3150.0, 4e3, 5e3,
                6300.0, 8e3, 1e4, 12500.0, 16e3, 2e4,
            ],
        );
        // Only those the sound can hold.
        assert_eq!(bands(8000, 1).last().unwrap().1, "2k");
        assert_eq!(
            bands(48_000, 3).iter().filter(|b| !b.1.is_empty()).count(),
            10
        );
    }

    #[test]
    fn a_tone_is_in_its_band_at_its_level() {
        // Long enough for the splash of its sudden start to fall away.
        let s = scope(sine(1000.0, 0.5, 100_000));
        let (octave, third) = (loudest(&s.octaves), loudest(&s.thirds));
        assert_eq!(
            (bands(RATE, 1)[octave].1, bands(RATE, 3)[third].1),
            ("1k", "1k")
        );
        // Half of full scale is 6 dB down, in its bands and overall.
        for b in [s.octaves[octave], s.thirds[third], s.overall] {
            assert!(
                (b.level + 6.02).abs() < 0.2 && (b.peak + 6.02).abs() < 0.2,
                "{b:?}"
            );
        }
        assert!(s.octaves[octave - 1].level < -50.0 && s.octaves[octave + 1].level < -50.0);
    }

    #[test]
    fn a_tone_is_in_its_row_of_the_spectrogram() {
        let s = scope(sine(1000.0, 0.5, 20_000));
        let p = s.spectrogram(65, 20);
        assert!(p.len() == 20 && p.iter().all(|(l, r)| l.len() == LABELS && r.len() == 60));
        let row = p.iter().position(|(l, _)| l == "  1k ").unwrap();
        let bright = |px: Pixel| px.map_or(0, |c| c[0] as u32 + c[1] as u32);
        let best = (0..20)
            .max_by_key(|&r| bright(p[r].1[59].0).max(bright(p[r].1[59].1)))
            .unwrap();
        assert_eq!(best, row);
        // 13 looks so far, 5 to a column: the rest is blank.
        assert!(
            p.iter()
                .all(|(_, r)| r[..57].iter().all(|&c| c == (None, None)))
        );
        // Far above the tone there's nothing.
        assert_eq!(p[0].1[59], (None, None));
        // Octaves are labelled from the bottom up.
        let labels: Vec<&str> = p
            .iter()
            .map(|(l, _)| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(
            labels,
            [
                "16k", "8k", "4k", "2k", "1k", "500", "250", "125", "63", "31"
            ]
        );
    }

    #[test]
    fn pink_noise_is_level_across_octaves() {
        // White noise through Paul Kellet's pinking filter.
        let mut seed = 1u32;
        let mut b = [0.0f64; 7];
        let pink = (0..400_000).map(move |_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let w = f64::from(seed) / f64::from(u32::MAX) * 2.0 - 1.0;
            b[0] = 0.99886 * b[0] + w * 0.0555179;
            b[1] = 0.99332 * b[1] + w * 0.0750759;
            b[2] = 0.96900 * b[2] + w * 0.1538520;
            b[3] = 0.86650 * b[3] + w * 0.3104856;
            b[4] = 0.55000 * b[4] + w * 0.5329522;
            b[5] = -0.7616 * b[5] - w * 0.0168980;
            let out = b.iter().sum::<f64>() + w * 0.5362;
            b[6] = w * 0.115926;
            (out * 0.05) as f32
        });
        // Averaged over many windows, not as the bars follow it.
        let samples: Vec<f32> = pink.collect();
        let s = scope(std::iter::empty());
        let mut sums = [0.0; 10];
        for w in samples.as_chunks::<WINDOW>().0 {
            let mut w: Vec<f32> = w.iter().zip(&s.hann).map(|(a, b)| a * b).collect();
            let mut bins = vec![Complex::default(); WINDOW / 2 + 1];
            s.fft.process(&mut w, &mut bins).unwrap();
            let power: Vec<f64> = bins
                .iter()
                .map(|c| f64::from(c.norm_sqr()) * s.unit)
                .collect();
            for (sum, (c, _)) in sums.iter_mut().zip(bands(RATE, 1)) {
                *sum += between(
                    &power,
                    f64::from(RATE) / WINDOW as f64,
                    c / 2f64.sqrt(),
                    c * 2f64.sqrt(),
                );
            }
        }
        // From 63 Hz; the top octave runs past what the filter covers.
        let db: Vec<f64> = sums[1..9].iter().map(|&p| decibels(p)).collect();
        let (lo, hi) = db
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &d| (a.min(d), b.max(d)));
        assert!(hi - lo < 3.0, "{db:?}");
    }

    #[test]
    fn silence_shows_nothing() {
        let s = scope(std::iter::repeat_n(0.0, 20_000));
        assert!(s.taken > 5);
        assert!(
            s.spectrogram(65, 10)
                .iter()
                .all(|(_, r)| r.iter().all(|&c| c == (None, None)))
        );
        assert!(
            s.analyzer(80, 10, None)
                .iter()
                .flatten()
                .all(|(_, ink)| ink.is_none())
        );
    }

    #[test]
    fn bars_fall_slowly_and_their_peaks_hold() {
        let mut s = scope(sine(1000.0, 1.0, 20_000));
        let at = loudest(&s.octaves);
        let silence = |s: &mut Scope, looks: usize| {
            let want = s.taken + looks;
            while s.taken < want {
                (0..500).for_each(|_| s.tap.push(0.0));
                s.advance(Instant::now());
            }
        };
        silence(&mut s, 20);
        let b = s.octaves[at];
        assert!(
            (-21.0..-10.0).contains(&b.level) && b.peak.abs() < 0.2,
            "{b:?}"
        );
        silence(&mut s, 30);
        let b = s.octaves[at];
        assert!(b.level < -35.0 && (-25.0..-5.0).contains(&b.peak), "{b:?}");
    }

    #[test]
    fn the_analyzer_fits_its_bands_to_the_width() {
        let s = scope(sine(1000.0, 1.0, 20_000));
        let lines = |cols, per| -> Vec<String> {
            s.analyzer(cols, 11, per)
                .iter()
                .map(|r| r.iter().map(|c| c.0).collect())
                .collect()
        };
        // Wide enough for the thirds, at two columns each.
        let wide = lines(80, None);
        assert!(wide.iter().all(|l| l.chars().count() == 80));
        let words = |l: &str| l.split_whitespace().map(String::from).collect::<Vec<_>>();
        let octaves = [
            "31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k", "all",
        ];
        assert_eq!(words(&wide[10]), octaves);
        // Full scale fills the 1 kHz bar to the top, right over its label.
        let x = wide[10].find("1k").unwrap();
        assert!(
            (0..10).all(|y| wide[y].chars().nth(x) == Some('█')),
            "{wide:#?}"
        );
        assert!(
            wide[0].starts_with("  0") && wide[3].starts_with("-20") && wide[9].starts_with("-60")
        );
        assert_eq!(
            wide[0].chars().filter(|&c| c == '█').count(),
            1 + 3,
            "{}",
            wide[0]
        );

        // Octaves in a narrower window, or when asked for.
        let narrow = lines(60, None);
        assert_eq!(
            narrow[0].chars().filter(|&c| c == '█').count(),
            4 + 3,
            "{}",
            narrow[0]
        );
        assert_eq!(
            lines(80, Some(1))[0].chars().filter(|&c| c == '█').count(),
            6 + 3
        );
        assert_eq!(
            lines(60, Some(3))[0].chars().filter(|&c| c == '█').count(),
            1 + 3
        );
        // Far too small: blank, but no panic.
        for (c, r) in [(0, 0), (5, 1), (15, 2), (19, 3), (20, 2)] {
            assert_eq!(s.analyzer(c, r, None).len(), r);
            assert_eq!(s.spectrogram(c, r).len(), r);
        }
    }

    #[test]
    fn pausing_freezes_it_and_seeking_clears_it() {
        let mut s = scope(sine(1000.0, 1.0, 20_000));
        let taken = s.taken;
        let later = Instant::now() + Duration::from_secs(5);
        assert!(!s.advance(later) && s.taken == taken);
        s.tap.sought();
        s.advance(later);
        assert!(s.taken == 0 && s.looks.is_empty());
        // What was heard before doesn't show after.
        (0..5000).for_each(|_| s.tap.push(0.0));
        assert!(s.advance(later + Duration::from_secs(1)));
        assert!(
            s.spectrogram(65, 10)
                .iter()
                .all(|(_, r)| r.iter().all(|&c| c == (None, None)))
        );
    }

    #[test]
    fn bursts_from_the_device_are_smoothed_out() {
        let tap = Tap::new();
        tap.set_rate(RATE);
        tap.set_delay(Duration::from_millis(50));
        let mut s = Scope::new(tap.clone());
        let t = Instant::now();
        s.advance(t);
        let mut looks = Vec::new();
        for ms in (0..2000).step_by(10) {
            if ms % 50 == 0 {
                (0..RATE / 20).for_each(|_| tap.push(0.5));
            }
            let before = s.taken;
            s.advance(t + Duration::from_millis(ms));
            looks.push(s.taken - before);
        }
        // 30 a second, one at a time.
        assert!(looks[20..].iter().all(|&n| n <= 1), "{looks:?}");
        assert!(
            (27..=31).contains(&looks[100..].iter().sum::<usize>()),
            "{looks:?}"
        );
    }
}
