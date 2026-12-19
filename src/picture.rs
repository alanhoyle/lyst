//! Images for the viewer and the browser's preview pane, drawn with half blocks: each
//! character cell shows two pixels, one above the other, as `▀` in the top
//! pixel's color on the bottom pixel's. That works in any terminal with
//! color, unlike the kitty and sixel image protocols, and draws like text,
//! so the pane needs nothing special to replace it.
//!
//! In a terminal that speaks kitty's or iTerm2's image protocol, the
//! viewer (not the preview pane) shows images at full resolution instead.
//!
//! Decoding and scaling are done by the `image` crate. Formats it doesn't
//! read (HEIF, AVIF, JPEG XL, PSD, raw camera files) keep their metadata
//! table only.

use crossterm::style::Color;
use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// An RGB color, or `None` for a transparent pixel.
pub type Pixel = Option<[u8; 3]>;

pub struct Picture {
    /// The image's own size, in pixels.
    pub size: (u32, u32),
    /// Each row of cells: its top and bottom pixels.
    pub rows: Vec<Vec<(Pixel, Pixel)>>,
}

/// The most memory decoding one image may take; bigger images aren't
/// previewed.
const MAX_ALLOC: u64 = 512 << 20;

/// How many of a pane's `rows` the picture takes, leaving room under it for
/// the metadata table in a tall pane.
pub fn rows_for(rows: usize) -> usize {
    if rows >= 12 { rows * 2 / 3 } else { rows }
}

/// The most pixels across or down kept of a decoded image: plenty for any
/// terminal, at two pixels a cell.
const MAX_KEPT: u32 = 2048;

/// The image at `path`, turned the way its EXIF orientation says, scaled to
/// fit `cols` × `rows` cells, keeping its proportions.
pub fn load(path: &Path, cols: usize, rows: usize) -> Result<Picture, String> {
    Ok(decode(path)?.fit(cols, rows))
}

/// A decoded image, ready to be scaled to the screen: turned the way its
/// EXIF orientation says, and its own size in pixels before being shrunk
/// to at most `MAX_KEPT` across and down.
pub struct Decoded {
    img: DynamicImage,
    pub size: (u32, u32),
}

/// Decodes the image at `path`.
pub fn decode(path: &Path) -> Result<Decoded, String> {
    decode_from(ImageReader::open(path).map_err(|e| e.to_string())?)
}

/// Decodes an image held in memory: one taken from an archive.
pub fn decode_bytes(bytes: &[u8]) -> Result<Decoded, String> {
    decode_from(ImageReader::new(std::io::Cursor::new(bytes)))
}

fn decode_from<R: std::io::BufRead + std::io::Seek>(
    reader: ImageReader<R>,
) -> Result<Decoded, String> {
    let mut reader = reader.with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    let size = (img.width(), img.height());
    if size.0 > MAX_KEPT || size.1 > MAX_KEPT {
        img = img.resize(MAX_KEPT, MAX_KEPT, FilterType::Triangle);
    }
    Ok(Decoded { img, size })
}

impl Decoded {
    /// The picture, scaled to fit `cols` × `rows` cells.
    pub fn fit(&self, cols: usize, rows: usize) -> Picture {
        let mut p = fit(&self.img, cols, rows);
        p.size = self.size;
        p
    }
}

/// `img` scaled to fit `cols` × `rows` cells: `cols` pixels across and two
/// pixels a cell down. Never scaled up past twice its size, so a small icon
/// stays small.
fn fit(img: &DynamicImage, cols: usize, rows: usize) -> Picture {
    let size = (img.width(), img.height());
    let (max_w, max_h) = (cols.max(1) as u32, (rows.max(1) * 2) as u32);
    let (max_w, max_h) = (
        max_w.min(size.0.saturating_mul(2)).max(1),
        max_h.min(size.1.saturating_mul(2)).max(1),
    );
    let small = img.resize(max_w, max_h, FilterType::Triangle).to_rgba8();
    let (w, h) = small.dimensions();
    let pixel = |x: u32, y: u32| -> Pixel {
        if y >= h {
            return None;
        }
        let [r, g, b, a] = small.get_pixel(x, y).0;
        (a >= 128).then_some([r, g, b])
    };
    let rows = (0..h.div_ceil(2))
        .map(|cy| {
            (0..w)
                .map(|x| (pixel(x, cy * 2), pixel(x, cy * 2 + 1)))
                .collect()
        })
        .collect();
    Picture { size, rows }
}

/// A terminal protocol that shows images pixel for pixel, rather than in
/// half blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Graphics {
    /// kitty's graphics protocol (kitty, Ghostty, Konsole).
    Kitty,
    /// iTerm2's inline images (iTerm2, WezTerm, mintty, rio, Warp).
    Iterm,
}

static ALLOWED: AtomicBool = AtomicBool::new(false);
static DETECTED: OnceLock<Option<Graphics>> = OnceLock::new();
/// Whether a picture sent with `Graphics` is on screen now.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Bumped whenever the screen is cleared or painted over, so a picture
/// that was sent before is sent again.
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// The id lyst's kitty image has: sending another with it replaces it.
const KITTY_ID: u32 = 1_597_431;

/// Lets the viewer ask the terminal about image protocols, which it does
/// only on a real terminal (not in tests). `LYST_GRAPHICS=off` keeps the
/// half blocks.
pub fn allow_graphics() {
    ALLOWED.store(
        std::env::var_os("LYST_GRAPHICS").is_none_or(|v| v != "off"),
        Ordering::Relaxed,
    );
}

/// The image protocol the terminal speaks, if any. Asked once, the first
/// time an image is viewed: kitty's is found by a query the terminal
/// answers, iTerm's by the terminal's name. Not inside tmux or screen,
/// which don't pass the pictures through.
///
/// On Windows kitty's isn't asked about: no Windows terminal speaks it, and
/// the console hands the answer back as separate key events.
pub fn graphics() -> Option<Graphics> {
    if !ALLOWED.load(Ordering::Relaxed) {
        return None;
    }
    *DETECTED.get_or_init(|| {
        if std::env::var_os("TMUX").is_some()
            || std::env::var("TERM").is_ok_and(|t| t.starts_with("screen") || t.starts_with("tmux"))
        {
            None
        } else if speaks_iterm(|name| std::env::var(name).ok()) {
            Some(Graphics::Iterm)
        } else if kitty_supported() {
            Some(Graphics::Kitty)
        } else {
            None
        }
    })
}

/// Whether the terminal is one that shows iTerm2's inline images, going by
/// what it says it is. ssh can pass `LC_TERMINAL` on, but not
/// `TERM_PROGRAM`. Konsole sets neither, only a variable of its own.
///
/// kitty and Ghostty don't show them, but started from one that does, they
/// can inherit its name. `TERM` is always their own.
fn speaks_iterm(var: impl Fn(&str) -> Option<String>) -> bool {
    if var("TERM").is_some_and(|t| t.contains("kitty") || t.contains("ghostty")) {
        return false;
    }
    let named =
        |name, known: &[&str]| var(name).is_some_and(|v| known.iter().any(|k| v.contains(k)));
    named(
        "TERM_PROGRAM",
        &["iTerm", "WezTerm", "mintty", "rio", "WarpTerminal"],
    ) || named("LC_TERMINAL", &["iTerm", "WezTerm", "mintty", "rio"])
        || var("KONSOLE_VERSION").is_some_and(|v| !v.is_empty())
}

/// Whether the terminal answers kitty's graphics query. Only in raw mode,
/// or the answer would wait for Enter and show on the screen.
#[cfg(unix)]
fn kitty_supported() -> bool {
    use std::io::IsTerminal;
    use std::os::fd::AsFd;
    let stdin = std::io::stdin();
    let (mut out, wait) = (std::io::stdout(), std::time::Duration::from_secs(2));
    if stdin.is_terminal() {
        return ask_kitty(stdin.as_fd(), &mut out, wait);
    }
    // Something is piped in: the keys come from the terminal itself.
    std::fs::File::open("/dev/tty").is_ok_and(|tty| ask_kitty(tty.as_fd(), &mut out, wait))
}

/// See `graphics`.
#[cfg(not(unix))]
fn kitty_supported() -> bool {
    false
}

/// Asks the terminal, by way of `out`, whether it would show a one-pixel
/// image, and then what kind of terminal it is. Nearly all answer the
/// second question, so that answer alone means no. One that answers
/// neither in time is taken not to.
#[cfg(unix)]
fn ask_kitty(
    tty: std::os::fd::BorrowedFd,
    out: &mut impl std::io::Write,
    wait: std::time::Duration,
) -> bool {
    use std::os::fd::AsRawFd;
    const QUERY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c";
    if out.write_all(QUERY).and_then(|()| out.flush()).is_err() {
        return false;
    }
    let give_up = std::time::Instant::now() + wait;
    let mut answer = Vec::new();
    while !answered(&answer) {
        if !readable(
            tty,
            give_up.saturating_duration_since(std::time::Instant::now()),
        ) {
            return false;
        }
        // One at a time, to leave what's typed after the answer alone.
        let mut byte = 0u8;
        // SAFETY: reads at most one byte into `byte`, from an open file.
        match unsafe { libc::read(tty.as_raw_fd(), (&raw mut byte).cast(), 1) } {
            1 => answer.push(byte),
            -1 if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
            _ => return false,
        }
    }
    let yes = b"\x1b_Gi=31;OK";
    answer.windows(yes.len()).any(|w| w == yes)
}

/// Whether `bytes` end with a terminal's answer to what kind it is:
/// `ESC [ ? 62 ; 4 c`. Keys typed meanwhile may come before it.
#[cfg(unix)]
fn answered(bytes: &[u8]) -> bool {
    let Some((b'c', rest)) = bytes.split_last() else {
        return false;
    };
    let numbers = rest
        .iter()
        .rev()
        .take_while(|b| b.is_ascii_digit() || **b == b';')
        .count();
    rest[..rest.len() - numbers].ends_with(b"\x1b[?")
}

/// Waits until there's something to read from `fd`. False if there isn't
/// in time. (With `select`, as macOS's `poll` doesn't take `/dev/tty`.)
#[cfg(unix)]
fn readable(fd: std::os::fd::BorrowedFd, wait: std::time::Duration) -> bool {
    use std::os::fd::AsRawFd;
    let fd = fd.as_raw_fd();
    let give_up = std::time::Instant::now() + wait;
    if fd < 0 || fd as usize >= libc::FD_SETSIZE {
        return false;
    }
    loop {
        let left = give_up.saturating_duration_since(std::time::Instant::now());
        let mut time = libc::timeval {
            tv_sec: left.as_secs() as _,
            tv_usec: left.subsec_micros() as _,
        };
        // SAFETY: the set is zeroed (empty) before use, and `fd` fits in it.
        let n = unsafe {
            let mut set: libc::fd_set = std::mem::zeroed();
            libc::FD_SET(fd, &mut set);
            libc::select(
                fd + 1,
                &mut set,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut time,
            )
        };
        match n {
            1.. => return true,
            // A resize, say, interrupts it.
            -1 if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                && !left.is_zero() => {}
            _ => return false,
        }
    }
}

/// The size of a character cell in pixels, if the terminal says.
pub fn cell_pixels() -> Option<(u32, u32)> {
    let s = crossterm::terminal::window_size().ok()?;
    let (w, h, c, r) = (
        u32::from(s.width),
        u32::from(s.height),
        u32::from(s.columns),
        u32::from(s.rows),
    );
    (w >= c && h >= r && c > 0 && r > 0).then(|| (w / c, h / r))
}

/// Counts screen clears: a picture is sent again after one.
pub fn epoch() -> u64 {
    EPOCH.load(Ordering::Relaxed)
}

/// The screen was cleared or painted over: a picture sent before is gone,
/// or partly covered.
pub fn screen_changed() {
    SHOWN.store(false, Ordering::Relaxed);
    EPOCH.fetch_add(1, Ordering::Relaxed);
}

/// Takes a picture sent with `Graphics` off the screen, before text is
/// drawn where it was. kitty draws its images over text, so they're
/// deleted; iTerm's are overwritten by the text itself.
pub fn hide(out: &mut impl std::io::Write) -> std::io::Result<()> {
    if SHOWN.load(Ordering::Relaxed) {
        if graphics() == Some(Graphics::Kitty) {
            write!(out, "\x1b_Ga=d,d=I,i={KITTY_ID},q=2\x1b\\")?;
        }
        screen_changed();
    }
    Ok(())
}

/// A picture ready to send to the terminal with an image protocol.
pub struct Graphic {
    /// Its size in cells.
    pub cells: (usize, usize),
    /// The escape sequence that draws it at the cursor.
    pub escape: Vec<u8>,
}

impl Graphic {
    /// Sends it, its top left corner at the cursor, and remembers it's
    /// on screen.
    pub fn send(&self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        out.write_all(&self.escape)?;
        SHOWN.store(true, Ordering::Relaxed);
        Ok(())
    }
}

impl Decoded {
    /// The picture at full resolution, scaled to fit `cols` × `rows`
    /// cells of `cell` pixels (guessed when the terminal doesn't say),
    /// never bigger than its own size.
    pub fn graphic(
        &self,
        g: Graphics,
        cols: usize,
        rows: usize,
        cell: Option<(u32, u32)>,
    ) -> Graphic {
        let (cw, ch) = cell.unwrap_or((8, 16));
        let (cols, rows) = (cols.max(1) as u32, rows.max(1) as u32);
        let (iw, ih) = (self.img.width().max(1), self.img.height().max(1));
        // The decoded image may have been shrunk: don't grow it past the
        // file's own size.
        let grow = f64::from(self.size.0) / f64::from(iw);
        let scale = (f64::from(cols * cw) / f64::from(iw))
            .min(f64::from(rows * ch) / f64::from(ih))
            .min(grow);
        let (pw, ph) = (
            ((f64::from(iw) * scale).round() as u32).max(1),
            ((f64::from(ih) * scale).round() as u32).max(1),
        );
        let cells = (
            pw.div_ceil(cw).clamp(1, cols) as usize,
            ph.div_ceil(ch).clamp(1, rows) as usize,
        );
        let img = if (pw, ph) == (iw, ih) {
            self.img.clone()
        } else {
            self.img.resize_exact(pw, ph, FilterType::CatmullRom)
        };
        let png = encode_png(&img);
        let escape = match g {
            Graphics::Kitty => kitty(&png, cell.is_none().then_some(cells)),
            Graphics::Iterm => iterm(&png, cells),
        };
        Graphic { cells, escape }
    }
}

/// `img` as a PNG file, compressed quickly: it's only sent to the terminal.
fn encode_png(img: &DynamicImage) -> Vec<u8> {
    use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
    let mut png = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, PngFilter::Adaptive);
    let result = if img.color().has_alpha() {
        img.to_rgba8().write_with_encoder(encoder)
    } else {
        img.to_rgb8().write_with_encoder(encoder)
    };
    result.map(|()| png).unwrap_or_default()
}

/// kitty's escape for a PNG, sent in chunks of 4096 base64 bytes as the
/// protocol asks. The cursor stays put (`C=1`) and the terminal doesn't
/// answer (`q=2`), so no reply turns up as keys. `cells` stretches it to
/// that many cells, when their size in pixels isn't known.
fn kitty(png: &[u8], cells: Option<(usize, usize)>) -> Vec<u8> {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let mut out = Vec::with_capacity(data.len() + data.len() / 4096 * 16 + 64);
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
    let n = chunks.len().max(1);
    for i in 0..n {
        let more = u8::from(i + 1 < n);
        if i == 0 {
            out.extend_from_slice(format!("\x1b_Ga=T,f=100,i={KITTY_ID},q=2,C=1").as_bytes());
            if let Some((c, r)) = cells {
                out.extend_from_slice(format!(",c={c},r={r}").as_bytes());
            }
            out.extend_from_slice(format!(",m={more};").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        }
        out.extend_from_slice(chunks.get(i).copied().unwrap_or_default());
        out.extend_from_slice(b"\x1b\\");
    }
    out
}

/// iTerm2's escape for a PNG, fitted to `cells` and leaving the cursor
/// where it was.
fn iterm(png: &[u8], (c, r): (usize, usize)) -> Vec<u8> {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    format!(
        "\x1b]1337;File=inline=1;size={};width={c};height={r};preserveAspectRatio=1;doNotMoveCursor=1:{data}\x07",
        png.len()
    )
    .into_bytes()
}

impl Picture {
    /// Its width in cells.
    pub fn width(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }
}

/// Paints a row of a picture's cells on `p`: the top pixel in the
/// foreground of `▀`, the bottom one behind it. Transparent pixels show
/// `blank`.
pub(crate) fn paint(
    p: &mut crate::app::Painter,
    row: &[(Pixel, Pixel)],
    truecolor: bool,
    blank: Color,
) {
    let color = |px: Pixel| px.map_or(blank, |c| color(c, truecolor));
    for &(top, bottom) in row {
        let (ch, fg, bg) = match (top, bottom) {
            (Some(_), _) => ('▀', color(top), color(bottom)),
            (None, Some(_)) => ('▄', color(bottom), blank),
            (None, None) => (' ', blank, blank),
        };
        p.put(crate::app::st(fg, bg), ch, 1);
    }
}

/// Whether `path` is an image, as lyst recognizes one. Only a regular file
/// is looked at: opening a named pipe (`lyst <(cmd)`) again would wait for
/// a writer forever.
pub fn is_image(path: &Path) -> bool {
    use crate::data::{Kind, media::What};
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    crate::archive::Origin::file(path)
        .ok()
        .and_then(|o| crate::data::detect(&o))
        .is_some_and(|k| matches!(k, Kind::Media(m) if m.what == What::Image))
}

/// Whether the terminal says it shows 24-bit color (most do, but only some
/// say so); otherwise colors are matched to the 256-color palette.
pub fn truecolor() -> bool {
    std::env::var("COLORTERM").is_ok_and(|v| matches!(v.as_str(), "truecolor" | "24bit"))
}

/// The terminal color for a pixel.
pub fn color([r, g, b]: [u8; 3], truecolor: bool) -> Color {
    if truecolor {
        return Color::Rgb { r, g, b };
    }
    // The 256-color palette: a 6×6×6 cube from 16, and 24 grays from 232.
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let level = |v: u8| (0..6).min_by_key(|&i| LEVELS[i].abs_diff(v)).unwrap_or(0);
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let cube = [LEVELS[ri], LEVELS[gi], LEVELS[bi]];
    let gray_i = ((u16::from(r) + u16::from(g) + u16::from(b)) / 3).saturating_sub(8) / 10;
    let gray_i = gray_i.min(23) as u8;
    let gray = 8 + gray_i * 10;
    let dist = |c: [u8; 3]| {
        c.iter()
            .zip([r, g, b])
            .map(|(&a, b)| u32::from(a.abs_diff(b)).pow(2))
            .sum::<u32>()
    };
    if dist([gray; 3]) < dist(cube) {
        Color::AnsiValue(232 + gray_i)
    } else {
        Color::AnsiValue(16 + 36 * ri as u8 + 6 * gi as u8 + bi as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn images_fit_their_cells_two_pixels_a_cell_down() {
        // 40 × 20 pixels, the top half red, the bottom half see-through.
        let img = RgbaImage::from_fn(40, 20, |_, y| {
            if y < 10 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        let p = fit(&DynamicImage::ImageRgba8(img), 20, 20);
        // Halved to fit 20 columns: 20 × 10 pixels, in 5 rows of cells.
        assert_eq!(p.size, (40, 20));
        assert_eq!((p.rows.len(), p.rows[0].len()), (5, 20));
        assert_eq!(p.rows[0][0], (Some([255, 0, 0]), Some([255, 0, 0])));
        assert_eq!(p.rows[4][19], (None, None));

        // An odd number of pixel rows leaves the last cell's bottom empty.
        let img = RgbaImage::from_pixel(3, 3, Rgba([0, 0, 255, 255]));
        let p = fit(&DynamicImage::ImageRgba8(img), 80, 40);
        // Small images grow to at most twice their size.
        assert_eq!((p.rows.len(), p.rows[0].len()), (3, 6));
        assert_eq!(p.rows[2][0], (Some([0, 0, 255]), Some([0, 0, 255])));

        let tall = RgbaImage::from_pixel(10, 100, Rgba([0, 0, 0, 255]));
        let p = fit(&DynamicImage::ImageRgba8(tall), 80, 10);
        assert_eq!((p.rows.len(), p.rows[0].len()), (10, 2));
    }

    #[test]
    fn iterm_s_protocol_goes_by_the_terminal_s_name() {
        let speaks =
            |name: &str, value: &str| speaks_iterm(|n| (n == name).then(|| value.to_string()));
        for t in ["iTerm.app", "WezTerm", "mintty", "rio", "WarpTerminal"] {
            assert!(speaks("TERM_PROGRAM", t), "{t}");
        }
        assert!(speaks("LC_TERMINAL", "iTerm2") && speaks("KONSOLE_VERSION", "230804"));
        assert!(!speaks("TERM_PROGRAM", "Apple_Terminal") && !speaks("TERM_PROGRAM", "vscode"));
        assert!(!speaks("KONSOLE_VERSION", "") && !speaks("TERM", "iTerm"));
        // Started from iTerm2, each has its name as well.
        let from_iterm = |term: &str| {
            speaks_iterm(|n| match n {
                "TERM" => Some(term.to_string()),
                "TERM_PROGRAM" => Some("iTerm.app".to_string()),
                "LC_TERMINAL" => Some("iTerm2".to_string()),
                _ => None,
            })
        };
        assert!(!from_iterm("xterm-kitty") && !from_iterm("xterm-ghostty"));
        assert!(from_iterm("xterm-256color"));
    }

    #[cfg(unix)]
    #[test]
    fn kitty_s_protocol_goes_by_the_terminal_s_answer() {
        use std::io::{Read, Write};
        use std::os::{fd::AsFd, unix::net::UnixStream};
        use std::time::{Duration, Instant};
        // A terminal that has `says` to say; what's left unread of it.
        let ask = |says: &[u8], wait| {
            let (mut terminal, mut keys) = UnixStream::pair().unwrap();
            terminal.write_all(says).unwrap();
            let mut asked = Vec::new();
            let yes = ask_kitty(keys.as_fd(), &mut asked, Duration::from_millis(wait));
            assert!(asked.starts_with(b"\x1b_G") && asked.ends_with(b"\x1b[c"));
            drop(terminal);
            let mut left = Vec::new();
            keys.read_to_end(&mut left).unwrap();
            (yes, left)
        };
        assert_eq!(ask(b"\x1b_Gi=31;OK\x1b\\\x1b[?62;c", 5000), (true, vec![]));
        // Keys typed before, between and after: the last are kept.
        assert_eq!(
            ask(b"jc\x1b_Gi=31;OK\x1b\\\x1b[Ac\x1b[?62;52;cjk", 5000),
            (true, b"jk".to_vec())
        );
        // Terminals without it: only the second answer, or an error.
        assert_eq!(ask(b"\x1b[?1;2c", 5000), (false, vec![]));
        assert_eq!(
            ask(b"\x1b_Gi=31;EINVAL:no\x1b\\\x1b[?62c", 5000),
            (false, vec![])
        );
        // No answer, or half of one: it doesn't wait forever.
        let start = Instant::now();
        assert!(!ask(b"", 50).0 && !ask(b"\x1b_Gi=31;OK\x1b\\\x1b[?6", 50).0);
        assert!(
            start.elapsed() >= Duration::from_millis(100)
                && start.elapsed() < Duration::from_secs(5)
        );
        // The terminal is gone.
        let (terminal, keys) = UnixStream::pair().unwrap();
        drop(terminal);
        assert!(!ask_kitty(
            keys.as_fd(),
            &mut Vec::new(),
            Duration::from_secs(5)
        ));
    }

    #[test]
    fn graphics_fit_the_text_area_in_whole_cells() {
        // 400 × 100 pixels, in cells of 10 × 20 pixels.
        let decoded = Decoded {
            img: DynamicImage::ImageRgb8(image::RgbImage::new(400, 100)),
            size: (400, 100),
        };
        // Fits 20 columns: 200 × 50 pixels, 20 × 3 cells.
        let g = decoded.graphic(Graphics::Kitty, 20, 20, Some((10, 20)));
        assert_eq!(g.cells, (20, 3));
        let s = String::from_utf8(g.escape).unwrap();
        assert!(
            s.starts_with(&format!("\x1b_Ga=T,f=100,i={KITTY_ID},q=2,C=1,m="))
                && s.ends_with("\x1b\\")
        );
        // Never grown past its own size: 40 × 5 cells.
        let g = decoded.graphic(Graphics::Iterm, 200, 200, Some((10, 20)));
        assert_eq!(g.cells, (40, 5));
        let s = String::from_utf8(g.escape).unwrap();
        assert!(
            s.starts_with("\x1b]1337;File=inline=1;")
                && s.contains(";width=40;height=5;")
                && s.ends_with('\x07')
        );
        // Without the cell size, kitty is told how many cells to fill.
        let g = decoded.graphic(Graphics::Kitty, 20, 20, None);
        assert!(
            String::from_utf8(g.escape)
                .unwrap()
                .contains(&format!(",c={},r={},", g.cells.0, g.cells.1))
        );

        // A big picture goes in chunks of 4096 bytes.
        let noise = image::RgbImage::from_fn(300, 300, |x, y| {
            image::Rgb([(x * 7 + y * 13) as u8, (x * y) as u8, (x ^ y) as u8])
        });
        let decoded = Decoded {
            img: DynamicImage::ImageRgb8(noise),
            size: (300, 300),
        };
        let s = String::from_utf8(
            decoded
                .graphic(Graphics::Kitty, 100, 100, Some((10, 20)))
                .escape,
        )
        .unwrap();
        let chunks: Vec<&str> = s.split("\x1b\\").filter(|c| !c.is_empty()).collect();
        assert!(chunks.len() > 2);
        assert!(
            chunks[1..chunks.len() - 1]
                .iter()
                .all(|c| c.starts_with("\x1b_Gm=1;"))
        );
        assert!(chunks.last().unwrap().starts_with("\x1b_Gm=0;"));
        assert!(
            chunks
                .iter()
                .all(|c| c.split_once(';').unwrap().1.len() <= 4096)
        );
    }

    #[test]
    fn colors_match_the_256_color_palette_without_truecolor() {
        assert_eq!(color([1, 2, 3], true), Color::Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(color([255, 0, 0], false), Color::AnsiValue(196));
        assert_eq!(color([0, 0, 0], false), Color::AnsiValue(16));
        assert_eq!(color([128, 128, 128], false), Color::AnsiValue(244));
        assert_eq!(
            color([95, 135, 175], false),
            Color::AnsiValue(16 + 36 + 12 + 3)
        );
    }

    #[test]
    fn the_sample_photo_loads() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/photo.jpg");
        let p = load(&path, 40, 10).unwrap();
        assert!(!p.rows.is_empty() && p.rows.len() <= 10 && p.rows[0].len() <= 40);
        assert!(
            load(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("samples/people.csv")
                    .as_path(),
                40,
                10
            )
            .is_err()
        );
        assert!(is_image(&path) && !is_image(Path::new(env!("CARGO_MANIFEST_DIR"))));
    }
}
