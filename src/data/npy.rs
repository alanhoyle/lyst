//! NumPy arrays: `.npy` files, and `.npz` zips of them (`numpy.savez`).
//!
//! An array is shown as a table: one column for 1-D, rows and columns for
//! 2-D, and for more dimensions a row for each index of all but the last,
//! labeled with it, and the last dimension across.

use super::{Builder, Kind, Listing, Parts, Table};
use crate::archive::{Cancelable, Contents, Entry, Origin};
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Most values read from an array; bigger ones show their first rows.
const MAX_CELLS: usize = 20_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Bool,
    Int,
    Uint,
    Float,
    Complex,
    /// Fixed-width UTF-32 text (`U`), of `size / 4` characters.
    Unicode,
    /// Fixed-width bytes (`S`).
    Bytes,
    Datetime,
    Timedelta,
}

#[derive(Clone, Debug, PartialEq)]
struct Dtype {
    ty: Type,
    /// Bytes per value.
    size: usize,
    big_endian: bool,
    /// For datetime64 and timedelta64: "D", "s", "ns", ...
    unit: String,
}

impl Dtype {
    fn parse(descr: &str) -> Result<Dtype, String> {
        let unsupported = || format!("lyst can't show NumPy arrays of type {descr}");
        let (big_endian, rest) = match descr.as_bytes().first() {
            Some(b'>') => (true, &descr[1..]),
            Some(b'<' | b'|' | b'=') => (false, &descr[1..]),
            _ => (false, descr),
        };
        let (code, rest) = rest.split_at_checked(1).ok_or_else(unsupported)?;
        let (num, unit) = match rest.split_once('[') {
            Some((n, u)) => (n, u.trim_end_matches(']').to_string()),
            None => (rest, String::new()),
        };
        let size: usize = num.parse().map_err(|_| unsupported())?;
        let ty = match (code, size) {
            ("b", 1) | ("?", 1) => Type::Bool,
            ("i", 1 | 2 | 4 | 8) => Type::Int,
            ("u", 1 | 2 | 4 | 8) => Type::Uint,
            ("f", 2 | 4 | 8) => Type::Float,
            ("c", 8 | 16) => Type::Complex,
            ("U", _) => Type::Unicode,
            ("S" | "a", _) => Type::Bytes,
            ("M", 8) => Type::Datetime,
            ("m", 8) => Type::Timedelta,
            _ => return Err(unsupported()),
        };
        let size = if ty == Type::Unicode { size * 4 } else { size };
        Ok(Dtype {
            ty,
            size,
            big_endian,
            unit,
        })
    }

    /// NumPy's name for it: float64, <U10, datetime64[ns].
    fn name(&self) -> String {
        let bits = self.size * 8;
        match self.ty {
            Type::Bool => "bool".into(),
            Type::Int => format!("int{bits}"),
            Type::Uint => format!("uint{bits}"),
            Type::Float => format!("float{bits}"),
            Type::Complex => format!("complex{bits}"),
            Type::Unicode => format!("<U{}", self.size / 4),
            Type::Bytes => format!("|S{}", self.size),
            Type::Datetime => format!("datetime64[{}]", self.unit),
            Type::Timedelta => format!("timedelta64[{}]", self.unit),
        }
    }

    fn uint(&self, b: &[u8]) -> u64 {
        let mut v = 0u64;
        if self.big_endian {
            for &x in b {
                v = v << 8 | x as u64;
            }
        } else {
            for &x in b.iter().rev() {
                v = v << 8 | x as u64;
            }
        }
        v
    }

    fn int(&self, b: &[u8]) -> i64 {
        let shift = 64 - 8 * b.len() as u32;
        ((self.uint(b) << shift) as i64) >> shift
    }

    fn float(&self, b: &[u8]) -> String {
        match b.len() {
            2 => format!("{}", half(self.uint(b) as u16)),
            4 => {
                let f = f32::from_bits(self.uint(b) as u32);
                if f.is_finite() {
                    format!("{f}")
                } else {
                    super::number(f as f64)
                }
            }
            _ => super::number(f64::from_bits(self.uint(b))),
        }
    }

    /// One value, as NumPy would print it.
    fn cell(&self, b: &[u8]) -> String {
        match self.ty {
            Type::Bool => (if b[0] != 0 { "True" } else { "False" }).into(),
            Type::Int => self.int(b).to_string(),
            Type::Uint => self.uint(b).to_string(),
            Type::Float => self.float(b).replace("Inf", "inf").replace("NaN", "nan"),
            Type::Complex => {
                let (re, im) = b.split_at(b.len() / 2);
                let im = self.float(im);
                let sign = if im.starts_with('-') { "" } else { "+" };
                format!("{}{sign}{im}j", self.float(re))
            }
            Type::Unicode => b
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| self.uint(c) as u32)
                .take_while(|&c| c != 0)
                .map(|c| char::from_u32(c).unwrap_or('\u{fffd}'))
                .collect(),
            Type::Bytes => {
                let end = b.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
                String::from_utf8_lossy(&b[..end]).into_owned()
            }
            Type::Datetime => datetime(self.int(b), &self.unit),
            Type::Timedelta => match self.int(b) {
                i64::MIN => "NaT".into(),
                v => format!("{v} {}", self.unit),
            },
        }
    }
}

/// An IEEE half-precision float.
fn half(h: u16) -> f32 {
    let sign = if h >> 15 == 1 { -1.0 } else { 1.0 };
    let exp = (h >> 10 & 0x1f) as i32;
    let frac = (h & 0x3ff) as f32;
    sign * match exp {
        0 => frac * 2f32.powi(-24),
        31 if frac == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + frac / 1024.0) * 2f32.powi(exp - 15),
    }
}

/// A datetime64 value of `unit`s since 1970, as NumPy prints it.
fn datetime(v: i64, unit: &str) -> String {
    use chrono::{DateTime, Months, NaiveDate};
    if v == i64::MIN {
        return "NaT".into();
    }
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
    let date = |d: Option<NaiveDate>| d.map(|d| d.to_string());
    let time = |secs: Option<i64>, nanos: i64, fmt: &str| {
        secs.and_then(|s| DateTime::from_timestamp(s, nanos as u32))
            .map(|t| t.naive_utc().format(fmt).to_string())
    };
    let shown = match unit {
        "Y" => Some((1970 + v).to_string()),
        "M" => {
            let m = Months::new(v.unsigned_abs() as u32);
            let d = if v >= 0 {
                epoch.checked_add_months(m)
            } else {
                epoch.checked_sub_months(m)
            };
            d.map(|d| d.format("%Y-%m").to_string())
        }
        "W" => date(
            v.checked_mul(7)
                .and_then(|d| epoch.checked_add_signed(chrono::Duration::try_days(d)?)),
        ),
        "D" => date(chrono::Duration::try_days(v).and_then(|d| epoch.checked_add_signed(d))),
        "h" => time(v.checked_mul(3600), 0, "%Y-%m-%dT%H"),
        "m" => time(v.checked_mul(60), 0, "%Y-%m-%dT%H:%M"),
        "s" => time(Some(v), 0, "%Y-%m-%dT%H:%M:%S"),
        "ms" => time(
            Some(v.div_euclid(1000)),
            v.rem_euclid(1000) * 1_000_000,
            "%Y-%m-%dT%H:%M:%S%.3f",
        ),
        "us" => time(
            Some(v.div_euclid(1_000_000)),
            v.rem_euclid(1_000_000) * 1000,
            "%Y-%m-%dT%H:%M:%S%.6f",
        ),
        "ns" => time(
            Some(v.div_euclid(1_000_000_000)),
            v.rem_euclid(1_000_000_000),
            "%Y-%m-%dT%H:%M:%S%.9f",
        ),
        _ => None,
    };
    shown.unwrap_or_else(|| format!("{v} {unit}"))
}

/// An array's header: its type, layout and shape.
#[derive(Debug, PartialEq)]
struct Header {
    dtype: Dtype,
    fortran: bool,
    shape: Vec<usize>,
    /// Where the values start.
    offset: usize,
}

impl Header {
    fn parse(b: &[u8]) -> Result<Header, String> {
        let bad = || "not a readable .npy array".to_string();
        if !b.starts_with(b"\x93NUMPY") || b.len() < 10 {
            return Err(bad());
        }
        let (len, start) = match b[6] {
            1 => (u16::from_le_bytes([b[8], b[9]]) as usize, 10),
            2 | 3 => {
                let n = b.get(8..12).ok_or_else(bad)?;
                (u32::from_le_bytes(n.try_into().unwrap()) as usize, 12)
            }
            _ => return Err(bad()),
        };
        let dict = b.get(start..start + len).ok_or_else(bad)?;
        let dict = String::from_utf8_lossy(dict);
        let value = |key: &str| -> Option<&str> {
            let at = dict
                .find(&format!("'{key}'"))
                .or_else(|| dict.find(&format!("\"{key}\"")))?;
            let rest = dict[at + key.len() + 2..]
                .trim_start()
                .strip_prefix(':')?
                .trim_start();
            Some(rest)
        };
        let descr = value("descr").ok_or_else(bad)?;
        let descr = match descr.as_bytes().first() {
            Some(q @ (b'\'' | b'"')) => descr[1..].split(*q as char).next().ok_or_else(bad)?,
            _ => return Err("lyst can't show NumPy arrays of records (structured types)".into()),
        };
        let fortran = value("fortran_order").ok_or_else(bad)?.starts_with("True");
        let shape = value("shape")
            .and_then(|s| s.strip_prefix('('))
            .and_then(|s| s.split(')').next())
            .ok_or_else(bad)?;
        let shape = shape
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_end_matches('L').parse::<usize>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| bad())?;
        Ok(Header {
            dtype: Dtype::parse(descr)?,
            fortran,
            shape,
            offset: start + len,
        })
    }

    fn count(&self) -> Option<usize> {
        self.shape.iter().try_fold(1usize, |a, &n| a.checked_mul(n))
    }

    fn shape_text(&self) -> String {
        match self.shape.len() {
            0 => "scalar".into(),
            _ => self
                .shape
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" × "),
        }
    }

    /// Bytes of values to read for the rows shown: all of them in Fortran
    /// order, else as many rows as fit in MAX_CELLS.
    fn wanted(&self) -> Option<usize> {
        let count = self.count()?;
        let shown = if self.fortran {
            count
        } else {
            count.min(MAX_CELLS.div_ceil(self.row_len()) * self.row_len())
        };
        shown.checked_mul(self.dtype.size)
    }

    fn row_len(&self) -> usize {
        match self.shape.len() {
            0 | 1 => 1,
            _ => self.shape.last().copied().unwrap_or(1).max(1),
        }
    }
}

/// Reads the header, and as much of the values as `wanted`.
fn read_array(r: &mut impl Read) -> io::Result<(Header, Vec<u8>)> {
    let mut head = super::read_up_to(r, 12);
    let need = match head.get(6) {
        Some(1) if head.len() >= 10 => 10 + u16::from_le_bytes([head[8], head[9]]) as usize,
        Some(2 | 3) if head.len() >= 12 => {
            12 + u32::from_le_bytes(head[8..12].try_into().unwrap()) as usize
        }
        _ => return Err(super::invalid("not a readable .npy array")),
    };
    if need > 1 << 20 {
        return Err(super::invalid("not a readable .npy array"));
    }
    head.extend(super::read_up_to(r, need - head.len()));
    let h = Header::parse(&head).map_err(super::invalid)?;
    let wanted = h
        .wanted()
        .filter(|&n| n as u64 <= crate::archive::MAX_IN_MEMORY);
    let wanted = wanted.ok_or_else(|| super::invalid("the array is too large to show"))?;
    let mut values = Vec::with_capacity(wanted);
    r.take(wanted as u64).read_to_end(&mut values)?;
    Ok((h, values))
}

/// The table for an array named `name`.
fn table(h: &Header, values: &[u8], name: &str) -> Table {
    let size = h.dtype.size;
    let available = values.len() / size.max(1);
    let total = h.count().unwrap_or(0);
    // A truncated Fortran-order array is missing values from every row.
    let cell = |flat: usize| {
        values
            .get(flat * size..(flat + 1) * size)
            .map(|b| h.dtype.cell(b))
            .unwrap_or_default()
    };
    let what = format!(
        "NumPy array {name}: {}, {}{}",
        h.dtype.name(),
        h.shape_text(),
        if h.fortran { ", Fortran order" } else { "" }
    );
    let mut cut = available < total;
    let mut b = match h.shape.len() {
        0 | 1 => {
            let mut b = Builder::new([name]);
            for i in 0..total.min(available) {
                if !b.row([cell(i)]) {
                    break;
                }
            }
            b
        }
        dims => {
            let cols = h.shape[dims - 1];
            let lead = &h.shape[..dims - 1];
            let rows = total.checked_div(cols).unwrap_or(0);
            // Fortran order: strides grow from the first dimension.
            let mut fstride = vec![1usize; dims];
            for k in 1..dims {
                fstride[k] = fstride[k - 1] * h.shape[k - 1];
            }
            let flat = |r: usize, c: usize| {
                if !h.fortran {
                    return r * cols + c;
                }
                let (mut rem, mut at) = (r, c * fstride[dims - 1]);
                for k in (0..dims - 1).rev() {
                    at += rem % lead[k] * fstride[k];
                    rem /= lead[k];
                }
                at
            };
            let label = |r: usize| {
                let mut idx = Vec::with_capacity(lead.len());
                let mut rem = r;
                for &n in lead.iter().rev() {
                    idx.push(rem % n);
                    rem /= n;
                }
                idx.iter()
                    .rev()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let labeled = dims > 2;
            let header = labeled
                .then(|| "index".to_string())
                .into_iter()
                .chain((0..cols).map(|c| c.to_string()));
            let mut b = Builder::new(header);
            for r in 0..rows {
                if !h.fortran && (r + 1) * cols > available {
                    cut = true;
                    break;
                }
                let cells = (0..cols).map(|c| cell(flat(r, c)));
                if !b.row(labeled.then(|| label(r)).into_iter().chain(cells)) {
                    break;
                }
            }
            b
        }
    };
    if cut {
        b.cut = true;
    }
    b.finish("NumPy", &what)
}

pub fn load(origin: &Origin, name: &str, cancel: &AtomicBool) -> io::Result<Contents> {
    let mut r = Cancelable {
        inner: origin.reader()?,
        cancel,
    };
    let (h, values) = read_array(&mut r)?;
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_end_matches(".npy");
    Ok(Contents::Table(Arc::new(table(&h, &values, name))))
}

/// An .npz's arrays, listed from their headers. One array is shown directly.
pub fn load_npz(origin: &Origin, cancel: &AtomicBool) -> io::Result<Contents> {
    let reader = Cancelable {
        inner: origin.reader()?,
        cancel,
    };
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| super::invalid(e.to_string()))?;
    let mut listing = Listing::new(String::new(), "Type\tShape\tName");
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| super::invalid(e.to_string()))?;
        if f.is_dir() {
            continue;
        }
        let Ok(name) = f.name().map(|n| n.trim_end_matches(".npy").to_string()) else {
            continue;
        };
        let head = super::read_up_to(&mut f, 64 << 10);
        let (ty, shape) = match Header::parse(&head) {
            Ok(h) => (h.dtype.name(), h.shape_text()),
            Err(_) => ("?".into(), "?".into()),
        };
        listing.row(&[&ty, &shape], &name);
    }
    if listing.len() == 1 {
        let e = Entry::part(&listing.entries[0].name, 0);
        return open_npz(origin, &e, cancel);
    }
    listing.summary = format!(
        "npz file: {}",
        super::plural(listing.len(), "array", "arrays")
    );
    // Members are opened by name, since entries skip the zip's directories.
    Ok(listing.finish(Kind::Npz, origin, Parts::None))
}

/// The array listed as `e` in an .npz.
pub fn open_npz(origin: &Origin, e: &Entry, cancel: &AtomicBool) -> io::Result<Contents> {
    let reader = Cancelable {
        inner: origin.reader()?,
        cancel,
    };
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| super::invalid(e.to_string()))?;
    let mut f = zip
        .by_name(&format!("{}.npy", e.name))
        .map_err(|e| super::invalid(e.to_string()))?;
    let (h, values) = read_array(&mut f)?;
    Ok(Contents::Table(Arc::new(table(&h, &values, &e.name))))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An .npy file's bytes.
    pub fn npy(descr: &str, fortran: bool, shape: &str, values: &[u8]) -> Vec<u8> {
        let mut dict = format!(
            "{{'descr': '{descr}', 'fortran_order': {}, 'shape': {shape}, }}",
            if fortran { "True" } else { "False" }
        );
        while (10 + dict.len() + 1) % 64 != 0 {
            dict.push(' ');
        }
        dict.push('\n');
        let mut v = b"\x93NUMPY\x01\x00".to_vec();
        v.extend((dict.len() as u16).to_le_bytes());
        v.extend(dict.as_bytes());
        v.extend(values);
        v
    }

    fn show(bytes: Vec<u8>) -> (String, String) {
        let (h, values) = read_array(&mut &bytes[..]).unwrap();
        let t = table(&h, &values, "x");
        (String::from_utf8(t.text.to_vec()).unwrap(), t.about)
    }

    fn le<T: Copy>(xs: &[T], f: impl Fn(T) -> Vec<u8>) -> Vec<u8> {
        xs.iter().flat_map(|&x| f(x)).collect()
    }

    #[test]
    fn one_and_two_dimensions() {
        let (text, about) = show(npy(
            "<f8",
            false,
            "(3,)",
            &le(&[1.5f64, -2.0, f64::NAN], |x| x.to_le_bytes().to_vec()),
        ));
        assert_eq!(text, "x\n1.5\n-2\nnan\n");
        assert_eq!(about, "NumPy array x: float64, 3: 3 rows × 1 column");
        let (text, _) = show(npy(
            "<i4",
            false,
            "(2, 3)",
            &le(&[1i32, 2, 3, 4, 5, 6], |x| x.to_le_bytes().to_vec()),
        ));
        assert_eq!(text, "0\t1\t2\n1\t2\t3\n4\t5\t6\n");
        // The same values in Fortran order are the transpose's layout.
        let (text, _) = show(npy(
            "<i4",
            true,
            "(2, 3)",
            &le(&[1i32, 4, 2, 5, 3, 6], |x| x.to_le_bytes().to_vec()),
        ));
        assert_eq!(text, "0\t1\t2\n1\t2\t3\n4\t5\t6\n");
    }

    #[test]
    fn more_dimensions_are_labeled() {
        let (text, _) = show(npy("|u1", false, "(2, 2, 2)", &[0, 1, 2, 3, 4, 5, 6, 7]));
        assert_eq!(
            text,
            "index\t0\t1\n0, 0\t0\t1\n0, 1\t2\t3\n1, 0\t4\t5\n1, 1\t6\t7\n"
        );
        let (text, _) = show(npy("|u1", true, "(2, 2, 2)", &[0, 4, 2, 6, 1, 5, 3, 7]));
        assert_eq!(
            text,
            "index\t0\t1\n0, 0\t0\t1\n0, 1\t2\t3\n1, 0\t4\t5\n1, 1\t6\t7\n"
        );
    }

    #[test]
    fn types() {
        let (text, _) = show(npy("|b1", false, "(2,)", &[1, 0]));
        assert_eq!(text, "x\nTrue\nFalse\n");
        let (text, _) = show(npy(">i2", false, "(2,)", &[0xff, 0xfe, 0x01, 0x00]));
        assert_eq!(text, "x\n-2\n256\n");
        let (text, _) = show(npy(
            "<U3",
            false,
            "(2,)",
            &le(&['a', 'b', '\0', 'é', 'x', 'y'], |c| {
                (c as u32).to_le_bytes().to_vec()
            }),
        ));
        assert_eq!(text, "x\nab\néxy\n");
        let (text, _) = show(npy("|S3", false, "(2,)", b"hi\0abc"));
        assert_eq!(text, "x\nhi\nabc\n");
        let (text, _) = show(npy("<f2", false, "(2,)", &[0x00, 0x3c, 0x00, 0xc0]));
        assert_eq!(text, "x\n1\n-2\n");
        let (text, _) = show(npy(
            "<c16",
            false,
            "(1,)",
            &le(&[1.0f64, -0.5], |x| x.to_le_bytes().to_vec()),
        ));
        assert_eq!(text, "x\n1-0.5j\n");
        let days = le(&[0i64, 19723, i64::MIN], |x| x.to_le_bytes().to_vec());
        let (text, about) = show(npy("<M8[D]", false, "(3,)", &days));
        assert_eq!(text, "x\n1970-01-01\n2024-01-01\nNaT\n");
        assert!(about.contains("datetime64[D]"));
        let (text, _) = show(npy("<M8[ms]", false, "(1,)", &1_500i64.to_le_bytes()));
        assert_eq!(text, "x\n1970-01-01T00:00:01.500\n");
        let (text, _) = show(npy("<f8", false, "()", &2.5f64.to_le_bytes()));
        assert_eq!(text, "x\n2.5\n");
    }

    #[test]
    fn unsupported_and_broken() {
        let err = |b: Vec<u8>| read_array(&mut &b[..]).unwrap_err().to_string();
        assert!(err(npy("|O", false, "(1,)", &[0; 8])).contains("type |O"));
        assert!(err(b"\x93NUMPY\x01\x00\xff".to_vec()).contains("not a readable"));
        let mut rec = npy("<f8", false, "(1,)", &[0; 8]);
        let at = rec.windows(7).position(|w| w == b"'<f8', ").unwrap();
        rec.splice(at..at + 5, *b"[('a'");
        assert!(err(rec).contains("records"));
        // Cut short: the values that are there are shown.
        let mut cut = npy(
            "<i4",
            false,
            "(3,)",
            &le(&[1i32, 2, 3], |x| x.to_le_bytes().to_vec()),
        );
        cut.truncate(cut.len() - 4);
        let (text, about) = show(cut);
        assert_eq!(text, "x\n1\n2\n");
        assert!(about.contains("only the first"));
    }
}
