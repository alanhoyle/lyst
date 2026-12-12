//! Images for the viewer and the browser's preview pane, drawn with half blocks: each
//! character cell shows two pixels, one above the other, as `▀` in the top
//! pixel's color on the bottom pixel's. That works in any terminal with
//! color, unlike the kitty and sixel image protocols, and draws like text,
//! so the pane needs nothing special to replace it.
//!
//! Decoding and scaling are done by the `image` crate. Formats it doesn't
//! read (HEIF, AVIF, JPEG XL, PSD, raw camera files) keep their metadata
//! table only.

use crossterm::style::Color;
use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType};
use std::path::Path;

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
    let mut reader = ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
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
    let (max_w, max_h) = (max_w.min(size.0.saturating_mul(2)).max(1), max_h.min(size.1.saturating_mul(2)).max(1));
    let small = img.resize(max_w, max_h, FilterType::Triangle).to_rgba8();
    let (w, h) = small.dimensions();
    let pixel = |x: u32, y: u32| -> Pixel {
        if y >= h {
            return None;
        }
        let [r, g, b, a] = small.get_pixel(x, y).0;
        (a >= 128).then_some([r, g, b])
    };
    let rows = (0..h.div_ceil(2)).map(|cy| (0..w).map(|x| (pixel(x, cy * 2), pixel(x, cy * 2 + 1))).collect()).collect();
    Picture { size, rows }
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
pub(crate) fn paint(p: &mut crate::app::Painter, row: &[(Pixel, Pixel)], truecolor: bool, blank: Color) {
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
    let dist = |c: [u8; 3]| c.iter().zip([r, g, b]).map(|(&a, b)| u32::from(a.abs_diff(b)).pow(2)).sum::<u32>();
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
        let img = RgbaImage::from_fn(40, 20, |_, y| if y < 10 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 0, 0]) });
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
    fn colors_match_the_256_color_palette_without_truecolor() {
        assert_eq!(color([1, 2, 3], true), Color::Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(color([255, 0, 0], false), Color::AnsiValue(196));
        assert_eq!(color([0, 0, 0], false), Color::AnsiValue(16));
        assert_eq!(color([128, 128, 128], false), Color::AnsiValue(244));
        assert_eq!(color([95, 135, 175], false), Color::AnsiValue(16 + 36 + 12 + 3));
    }

    #[test]
    fn the_sample_photo_loads() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/photo.jpg");
        let p = load(&path, 40, 10).unwrap();
        assert!(!p.rows.is_empty() && p.rows.len() <= 10 && p.rows[0].len() <= 40);
        assert!(load(Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/people.csv").as_path(), 40, 10).is_err());
        assert!(is_image(&path) && !is_image(Path::new(env!("CARGO_MANIFEST_DIR"))));
    }
}
