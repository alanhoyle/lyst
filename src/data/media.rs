//! Images, audio and video, shown as a table of their metadata: one row
//! per field, in sections (Image, Exif, GPS, Audio, ID3v2, ...).
//!
//! - Images: dimensions (imagesize) and EXIF (nom-exif), including a
//!   decimal GPS position.
//! - Audio: duration, bitrate, sample rate and channels, every tag, and
//!   embedded pictures by type and size (lofty).
//! - Video: duration, dimensions, creation date, camera and location
//!   (nom-exif, or the AVI header), plus an MP4's audio track and tags
//!   (lofty).
//!
//! Formats are recognized by their contents with `infer`, whatever the
//! file's name; only those that can be read are taken.

use super::{Builder, Table};
use crate::archive::{Contents, Origin, ReadSeek};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use nom_exif::{EntryValue, ExifTag, IfdKind, MediaKind, MediaParser, MediaSource, TrackInfoTag};
use std::io::{self, BufReader};
use std::sync::Arc;

/// What kind of media a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Image,
    Audio,
    Video,
}

/// A media file's kind and its format's name: "JPEG", "FLAC", "MP4".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Media {
    pub what: What,
    pub label: &'static str,
}

/// The formats read, by the MIME type `infer` gives them.
const FORMATS: &[(&str, What, &str)] = &[
    ("image/jpeg", What::Image, "JPEG"),
    ("image/png", What::Image, "PNG"),
    ("image/gif", What::Image, "GIF"),
    ("image/webp", What::Image, "WebP"),
    ("image/tiff", What::Image, "TIFF"),
    ("image/x-canon-cr2", What::Image, "CR2"),
    ("image/bmp", What::Image, "BMP"),
    ("image/heif", What::Image, "HEIF"),
    ("image/avif", What::Image, "AVIF"),
    ("image/jxl", What::Image, "JPEG XL"),
    ("image/vnd.adobe.photoshop", What::Image, "PSD"),
    ("image/vnd.microsoft.icon", What::Image, "ICO"),
    ("audio/mpeg", What::Audio, "MP3"),
    ("audio/x-flac", What::Audio, "FLAC"),
    ("audio/ogg", What::Audio, "Ogg"),
    ("audio/opus", What::Audio, "Opus"),
    ("audio/x-wav", What::Audio, "WAV"),
    ("audio/x-aiff", What::Audio, "AIFF"),
    ("audio/m4a", What::Audio, "M4A"),
    ("audio/aac", What::Audio, "AAC"),
    ("audio/x-ape", What::Audio, "APE"),
    ("video/mp4", What::Video, "MP4"),
    ("video/x-m4v", What::Video, "M4V"),
    ("video/quicktime", What::Video, "QuickTime"),
    ("video/x-matroska", What::Video, "Matroska"),
    ("video/webm", What::Video, "WebM"),
    ("video/x-msvideo", What::Video, "AVI"),
];

/// Recognizes an image, audio or video file from its first bytes.
pub fn detect(head: &[u8]) -> Option<Media> {
    // Media files are binary from the start; text that happens to begin
    // like one ("BM...", "ID3...") is left alone.
    if !binary(head) {
        return None;
    }
    let mime = infer::get(head)?.mime_type();
    FORMATS
        .iter()
        .find(|f| f.0 == mime)
        .map(|&(_, what, label)| Media { what, label })
}

fn binary(head: &[u8]) -> bool {
    head.contains(&0) || matches!(std::str::from_utf8(head), Err(e) if e.error_len().is_some())
}

/// The metadata table, or an error if none could be read, when the file
/// is shown as it is.
pub fn load(origin: &Origin, m: Media) -> io::Result<Contents> {
    let mut rows = Rows::default();
    rows.add("File", "Format", m.label);
    let read = match m.what {
        What::Image => image(origin, &mut rows),
        What::Audio => audio(origin, &mut rows, None),
        What::Video => video(origin, &mut rows, m),
    };
    if let Err(e) = read
        && rows.0.len() <= 1
    {
        return Err(super::invalid(format!(
            "not a readable {} file: {e}",
            m.label
        )));
    }
    let noun = match m.what {
        What::Image => "image",
        What::Audio => "audio",
        What::Video => "video",
    };
    Ok(Contents::Table(Arc::new(
        rows.table(m.label, &format!("{} {noun} metadata", m.label)),
    )))
}

/// Rows of section, field and value.
#[derive(Default)]
struct Rows(Vec<[String; 3]>);

impl Rows {
    fn add(&mut self, section: &str, field: &str, value: impl Into<String>) {
        let value = value.into();
        if !value.trim().is_empty() {
            self.0.push([section.into(), field.into(), value]);
        }
    }

    fn table(self, label: &'static str, what: &str) -> Table {
        let mut b = Builder::new(["Section", "Field", "Value"]);
        for r in &self.0 {
            b.row(r);
        }
        b.finish(label, what)
    }
}

type Result = std::result::Result<(), String>;

fn reader(origin: &Origin) -> std::result::Result<Box<dyn ReadSeek + '_>, String> {
    origin.reader().map_err(|e| e.to_string())
}

fn image(origin: &Origin, rows: &mut Rows) -> Result {
    let size = imagesize::reader_size(BufReader::new(reader(origin)?));
    if let Ok(s) = &size {
        rows.add("Image", "Dimensions", format!("{} × {}", s.width, s.height));
    }
    let ms = MediaSource::seekable(reader(origin)?).map_err(|e| e.to_string())?;
    if ms.kind() != MediaKind::Image {
        return size.map(drop).map_err(|e| e.to_string());
    }
    // Formats without EXIF (GIF, BMP, ...) fail here; the size is enough.
    let Ok(iter) = MediaParser::new().parse_exif(ms) else {
        return size.map(drop).map_err(|e| e.to_string());
    };
    let gps = iter.parse_gps().ok().flatten();
    for e in iter {
        let Some(v) = e.value() else { continue };
        let section = match e.ifd_kind() {
            IfdKind::Tiff if e.ifd().as_usize() == 0 => "Image".to_string(),
            IfdKind::Tiff if e.ifd().as_usize() == 1 => "Thumbnail".to_string(),
            IfdKind::Tiff => format!("Image {}", e.ifd().as_usize()),
            IfdKind::Exif => "Exif".into(),
            IfdKind::Gps => "GPS".into(),
            IfdKind::Interop => "Interop".into(),
            _ => "Other".into(),
        };
        let field = match e.tag() {
            // Where other directories are in the file: no use to a reader.
            nom_exif::TagOrCode::Tag(
                ExifTag::ExifOffset | ExifTag::GPSInfo | ExifTag::InteropOffset,
            ) => continue,
            nom_exif::TagOrCode::Tag(t) => t.to_string(),
            nom_exif::TagOrCode::Unknown(c) => format!("Tag 0x{c:04x}"),
        };
        rows.add(&section, &field, value(v));
    }
    if let Some(g) = gps
        && let (Some(lat), Some(lon)) = (g.latitude_decimal(), g.longitude_decimal())
    {
        rows.add("GPS", "Position", position(lat, lon, g.altitude_meters()));
    }
    Ok(())
}

fn position(lat: f64, lon: f64, alt: Option<f64>) -> String {
    let mut s = format!("{lat:.6}, {lon:.6}");
    if let Some(a) = alt {
        s += &format!(" ({} m)", trimmed(a, 1));
    }
    s
}

/// Reads tags and audio properties with lofty, as the given type or as
/// recognized from the contents.
fn audio(origin: &Origin, rows: &mut Rows, as_type: Option<FileType>) -> Result {
    let probe = lofty::probe::Probe::new(reader(origin)?);
    let probe = match as_type {
        Some(t) => probe.set_file_type(t),
        None => probe.guess_file_type().map_err(|e| e.to_string())?,
    };
    let f = probe.read().map_err(|e| e.to_string())?;
    let p = f.properties();
    if as_type.is_none() && !p.duration().is_zero() {
        rows.add("Audio", "Duration", duration(p.duration().as_secs_f64()));
    }
    if let Some(b) = p.audio_bitrate().or(p.overall_bitrate()).filter(|&b| b > 0) {
        rows.add("Audio", "Bitrate", format!("{b} kbps"));
    }
    if let Some(r) = p.sample_rate().filter(|&r| r > 0) {
        rows.add("Audio", "Sample rate", format!("{r} Hz"));
    }
    if let Some(b) = p.bit_depth().filter(|&b| b > 0) {
        rows.add("Audio", "Bit depth", format!("{b} bits"));
    }
    if let Some(c) = p.channels().filter(|&c| c > 0) {
        let named = match c {
            1 => "1 (mono)".to_string(),
            2 => "2 (stereo)".to_string(),
            n => n.to_string(),
        };
        rows.add("Audio", "Channels", named);
    }
    for tag in f.tags() {
        let section = tag_name(tag.tag_type());
        for item in tag.items() {
            let field = words(&format!("{:?}", item.key()));
            let v = match item.value() {
                lofty::tag::ItemValue::Text(t) | lofty::tag::ItemValue::Locator(t) => t.clone(),
                lofty::tag::ItemValue::Binary(b) => crate::compress::size(b.len() as u64),
            };
            rows.add(section, &field, v);
        }
        for pic in tag.pictures() {
            let mut v = words(&format!("{:?}", pic.pic_type()));
            if let Some(m) = pic.mime_type() {
                v += &format!(", {m}");
            }
            if let Ok(s) = imagesize::blob_size(pic.data()) {
                v += &format!(", {} × {}", s.width, s.height);
            }
            v += &format!(", {}", crate::compress::size(pic.data().len() as u64));
            if let Some(d) = pic.description().filter(|d| !d.is_empty()) {
                v += &format!(": {d}");
            }
            rows.add(section, "Picture", v);
        }
    }
    Ok(())
}

fn tag_name(t: lofty::tag::TagType) -> &'static str {
    use lofty::tag::TagType as T;
    match t {
        T::Ape => "APE",
        T::Id3v1 => "ID3v1",
        T::Id3v2 => "ID3v2",
        T::Mp4Ilst => "MP4 tags",
        T::VorbisComments => "Vorbis comments",
        T::RiffInfo => "RIFF INFO",
        T::AiffText => "AIFF text",
        _ => "Tags",
    }
}

fn video(origin: &Origin, rows: &mut Rows, m: Media) -> Result {
    if m.label == "AVI" {
        return avi(origin, rows);
    }
    let ms = MediaSource::seekable(reader(origin)?).map_err(|e| e.to_string())?;
    let track = MediaParser::new()
        .parse_track(ms)
        .map_err(|e| e.to_string());
    if let Ok(t) = &track {
        if let Some(ms) = t.get(TrackInfoTag::DurationMs).and_then(number) {
            rows.add("Video", "Duration", duration(ms / 1000.0));
        }
        if let (Some(w), Some(h)) = (t.get(TrackInfoTag::Width), t.get(TrackInfoTag::Height)) {
            rows.add("Video", "Dimensions", format!("{w} × {h}"));
        }
        let fields = [
            (TrackInfoTag::CreateDate, "Created"),
            (TrackInfoTag::Make, "Make"),
            (TrackInfoTag::Model, "Model"),
            (TrackInfoTag::Software, "Software"),
            (TrackInfoTag::Author, "Author"),
        ];
        for (tag, name) in fields {
            if let Some(v) = t.get(tag) {
                rows.add("Video", name, value(v));
            }
        }
        match t.gps_info().and_then(|g| {
            Some((
                g.latitude_decimal()?,
                g.longitude_decimal()?,
                g.altitude_meters(),
            ))
        }) {
            Some((lat, lon, alt)) => rows.add("Video", "Position", position(lat, lon, alt)),
            // As recorded, in ISO 6709: "+35.9045-079.0469+123/".
            None => {
                if let Some(v) = t.get(TrackInfoTag::GpsIso6709) {
                    rows.add("Video", "Position", value(v));
                }
            }
        }
    }
    // An MP4's audio track and iTunes-style tags (title, encoder).
    if matches!(m.label, "MP4" | "M4V" | "QuickTime") {
        let _ = audio(origin, rows, Some(FileType::Mp4));
    }
    track.map(drop)
}

/// An AVI's main header: frame count and rate, and dimensions.
fn avi(origin: &Origin, rows: &mut Rows) -> Result {
    let head = super::read_up_to(&mut reader(origin)?, 128);
    if head.len() < 72 || &head[12..16] != b"LIST" || &head[20..28] != b"hdrlavih" {
        return Err("no AVI header".into());
    }
    let u32_at = |i: usize| u32::from_le_bytes(head[i..i + 4].try_into().unwrap());
    let (frame_us, frames, streams, w, h) =
        (u32_at(32), u32_at(48), u32_at(56), u32_at(64), u32_at(68));
    if frame_us > 0 && frames > 0 {
        rows.add(
            "Video",
            "Duration",
            duration(frames as f64 * frame_us as f64 / 1e6),
        );
        rows.add(
            "Video",
            "Frame rate",
            format!("{} fps", trimmed(1e6 / frame_us as f64, 3)),
        );
    }
    rows.add("Video", "Frames", frames.to_string());
    rows.add("Video", "Dimensions", format!("{w} × {h}"));
    rows.add("Video", "Streams", streams.to_string());
    Ok(())
}

fn number(v: &EntryValue) -> Option<f64> {
    Some(match v {
        EntryValue::U8(n) => *n as f64,
        EntryValue::U16(n) => *n as f64,
        EntryValue::U32(n) => *n as f64,
        EntryValue::U64(n) => *n as f64,
        EntryValue::I32(n) => *n as f64,
        EntryValue::I64(n) => *n as f64,
        EntryValue::F64(n) => *n,
        _ => return None,
    })
}

/// An EXIF or track value as text: rationals as decimals (exposure times
/// as 1/250), dates in ISO order, byte strings as text when they are.
fn value(v: &EntryValue) -> String {
    match v {
        EntryValue::Text(t) => t.trim_end_matches(['\0', ' ']).to_string(),
        EntryValue::URational(r) => ratio(r.numerator() as f64, r.denominator() as f64),
        EntryValue::IRational(r) => ratio(r.numerator() as f64, r.denominator() as f64),
        EntryValue::DateTime(d) => d.format("%Y-%m-%d %H:%M:%S %:z").to_string(),
        EntryValue::NaiveDateTime(d) => d.format("%Y-%m-%d %H:%M:%S").to_string(),
        EntryValue::F32(x) => trimmed(*x as f64, 4),
        EntryValue::F64(x) => trimmed(*x, 4),
        EntryValue::Undefined(b) => bytes(b),
        EntryValue::URationalArray(a) => list(
            a.iter()
                .map(|r| ratio(r.numerator() as f64, r.denominator() as f64)),
        ),
        EntryValue::IRationalArray(a) => list(
            a.iter()
                .map(|r| ratio(r.numerator() as f64, r.denominator() as f64)),
        ),
        EntryValue::U8Array(a) => list(a.iter().map(u8::to_string)),
        EntryValue::U16Array(a) => list(a.iter().map(u16::to_string)),
        EntryValue::U32Array(a) => list(a.iter().map(u32::to_string)),
        other => other.to_string(),
    }
}

fn ratio(n: f64, d: f64) -> String {
    if d == 0.0 {
        return "undefined".into();
    }
    if n == 1.0 && d > 1.0 {
        return format!("1/{d}");
    }
    trimmed(n / d, 4)
}

/// A number with at most `places` decimals, without trailing zeros.
fn trimmed(x: f64, places: usize) -> String {
    let s = format!("{x:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Up to 16 values, separated by commas; a count if there are more.
fn list(items: impl ExactSizeIterator<Item = String>) -> String {
    let n = items.len();
    if n > 16 {
        format!("{n} values")
    } else {
        items.collect::<Vec<_>>().join(", ")
    }
}

/// Bytes as text if they are (ExifVersion "0232", a UserComment after its
/// character set code), else their size.
fn bytes(b: &[u8]) -> String {
    let text = match b {
        [b'A', b'S', b'C', b'I', b'I', 0, 0, 0, rest @ ..]
        | [0, 0, 0, 0, 0, 0, 0, 0, rest @ ..] => rest,
        _ => b,
    };
    let text = text.strip_suffix(&[0]).unwrap_or(text);
    let trimmed = text.trim_ascii_end();
    if trimmed.iter().all(|&c| (0x20..0x7f).contains(&c))
        && (!trimmed.is_empty() || text.len() < b.len())
    {
        String::from_utf8_lossy(trimmed).into_owned()
    } else {
        crate::compress::size(b.len() as u64)
    }
}

/// A duration as h:mm:ss or m:ss, with tenths.
fn duration(secs: f64) -> String {
    let tenths = (secs * 10.0).round() as u64;
    let (h, m, s, t) = (
        tenths / 36000,
        tenths / 600 % 60,
        tenths / 10 % 60,
        tenths % 10,
    );
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{t}")
    } else {
        format!("{m}:{s:02}.{t}")
    }
}

/// A Rust identifier as words: "TrackTitle" as "Track title".
fn words(id: &str) -> String {
    let mut s = String::new();
    for (i, c) in id.chars().enumerate() {
        if i > 0 && c.is_ascii_uppercase() {
            s.push(' ');
            s.push(c.to_ascii_lowercase());
        } else {
            s.push(c);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection_needs_binary_contents() {
        assert_eq!(
            detect(b"\xff\xd8\xff\xe0\0\x10JFIF\0"),
            Some(Media {
                what: What::Image,
                label: "JPEG"
            })
        );
        assert_eq!(
            detect(b"ID3\x04\0\0\0\0\0\x10"),
            Some(Media {
                what: What::Audio,
                label: "MP3"
            })
        );
        assert_eq!(
            detect(b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom"),
            Some(Media {
                what: What::Video,
                label: "MP4"
            })
        );
        // Text beginning like a bitmap or an MP3 tag.
        assert_eq!(detect(b"BM is a text file"), None);
        assert_eq!(detect(b"ID3 tags explained"), None);
        // Recognized, but not read: MIDI.
        assert_eq!(detect(b"MThd\0\0\0\x06\0\x01"), None);
    }

    #[test]
    fn values_read_naturally() {
        use nom_exif::URational;
        assert_eq!(
            value(&EntryValue::URational(URational::new(1, 250))),
            "1/250"
        );
        assert_eq!(value(&EntryValue::URational(URational::new(28, 10))), "2.8");
        assert_eq!(value(&EntryValue::URational(URational::new(72, 1))), "72");
        assert_eq!(
            value(&EntryValue::URational(URational::new(1, 0))),
            "undefined"
        );
        assert_eq!(value(&EntryValue::Undefined(b"0232".to_vec())), "0232");
        assert_eq!(
            value(&EntryValue::Undefined(b"ASCII\0\0\0hello\0".to_vec())),
            "hello"
        );
        assert_eq!(value(&EntryValue::Undefined(vec![1, 2, 0xff])), "3 bytes");
        assert_eq!(value(&EntryValue::U8Array(vec![2, 2, 0, 0])), "2, 2, 0, 0");
        assert_eq!(value(&EntryValue::U16Array(vec![0; 20])), "20 values");
        assert_eq!(value(&EntryValue::Text("Canon\0\0".into())), "Canon");
    }

    fn sample(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("samples")
            .join(name);
        let origin = Origin::file(&path).unwrap();
        let head = super::super::read_up_to(&mut origin.reader().unwrap(), 512);
        let m = detect(&head).unwrap();
        match load(&origin, m).unwrap() {
            Contents::Table(t) => String::from_utf8(t.text.to_vec()).unwrap(),
            _ => panic!("not a table"),
        }
    }

    #[test]
    fn samples() {
        let photo = sample("photo.jpg");
        for row in [
            "Image\tMake\tLyst Optics",
            "Exif\tFNumber\t2.8",
            "Exif\tDateTimeOriginal\t2024-03-04 10:22:31",
            "GPS\tGPSLatitude\t35, 54, 16.2",
        ] {
            assert!(photo.lines().any(|l| l == row), "{row} in {photo}");
        }
        assert!(
            !photo.contains("ExifOffset"),
            "pointers to other directories are left out"
        );
        let song = sample("tone.mp3");
        for row in [
            "File\tFormat\tMP3",
            "Audio\tSample rate\t8000 Hz",
            "Audio\tChannels\t1 (mono)",
            "ID3v2\tTrack number\t1",
        ] {
            assert!(song.lines().any(|l| l == row), "{row} in {song}");
        }
        let clip = sample("clip.mov");
        for row in [
            "File\tFormat\tQuickTime",
            "Video\tDuration\t0:01.0",
            "Video\tPosition\t35.904500, -79.046900 (123 m)",
        ] {
            assert!(clip.lines().any(|l| l == row), "{row} in {clip}");
        }
    }

    #[test]
    fn unreadable_files_are_errors() {
        let origin = Origin::Bytes(Arc::from(&b"ID3\x04\0\0\0\0\0\x10garbage"[..]));
        let m = detect(&b"ID3\x04\0\0\0\0\0\x10"[..]).unwrap();
        assert!(load(&origin, m).is_err());
    }

    #[test]
    fn durations_and_words() {
        assert_eq!(duration(4.52), "0:04.5");
        assert_eq!(duration(205.4), "3:25.4");
        assert_eq!(duration(3723.0), "1:02:03.0");
        assert_eq!(words("TrackTitle"), "Track title");
        assert_eq!(words("CoverFront"), "Cover front");
        assert_eq!(
            position(35.9045, -79.0469, Some(123.0)),
            "35.904500, -79.046900 (123 m)"
        );
    }
}
