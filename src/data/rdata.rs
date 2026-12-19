//! Saved R objects: `.rds` files (`saveRDS`) and workspaces (`.RData`,
//! `.rda`, from `save`), in R's XDR serialization format, versions 2 and 3,
//! plain or compressed with gzip, bzip2 or xz.
//!
//! Data frames (and tibbles), matrices and vectors are shown as tables;
//! factors show their levels, `Date` and `POSIXct` their dates. A list, or
//! a workspace, is a listing of its elements. Functions, environments and
//! the like are read past, and shown only as what they are.

use super::{Builder, Kind, Listing, Parts};
use crate::archive::{Contents, Origin};
use crate::compress::{self, Stop};
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Deepest nesting read; deeper (or malicious) input is refused rather
/// than overflowing the stack.
const MAX_DEPTH: usize = 400;

/// A deserialized R object.
#[derive(Debug, Default)]
pub struct Obj {
    pub data: Data,
    pub attrs: Vec<(String, Arc<Obj>)>,
}

#[derive(Debug, Default)]
pub enum Data {
    #[default]
    Null,
    Lgl(Vec<i32>),
    Int(Vec<i32>),
    Real(Vec<f64>),
    Cplx(Vec<(f64, f64)>),
    Str(Vec<Option<String>>),
    Raw(Vec<u8>),
    /// A list (or expression vector).
    List(Vec<Arc<Obj>>),
    /// A pairlist, with its tags.
    Pairs(Vec<(Option<String>, Arc<Obj>)>),
    Sym(String),
    /// A string's contents, only seen inside character vectors.
    Char(Option<String>),
    /// Something lyst doesn't show, by its R type: "function", "environment".
    Other(&'static str),
}

const NA_INT: i32 = i32::MIN;

fn is_na_real(x: f64) -> bool {
    x.is_nan() && x.to_bits() & 0xffff_ffff == 1954
}

// -------------------------------------------------------------- reading

/// Whether a file starting with `head` might be an R file: compressed, or
/// R's own format.
pub(crate) fn might_be(head: &[u8]) -> bool {
    compress::detect(head).is_some() || is_r_stream(head)
}

/// R's XDR format, alone (.rds) or after a workspace's magic (.RData).
fn is_r_stream(b: &[u8]) -> bool {
    let b = b
        .strip_prefix(b"RDX2\n")
        .or_else(|| b.strip_prefix(b"RDX3\n"))
        .unwrap_or(b);
    b.starts_with(b"X\n\0\0\0\x02") || b.starts_with(b"X\n\0\0\0\x03")
}

/// Whether the (possibly compressed) file starting with `head` is an R file.
pub(crate) fn is_r(origin: &Origin, head: &[u8]) -> bool {
    let never = AtomicBool::new(false);
    might_be(head) && decompress(origin, head, 16, &never).is_ok_and(|b| is_r_stream(&b))
}

/// Decompresses up to `limit` bytes of the file starting with `head`; more
/// is an error, unless `limit` is small, when it's just where reading stops.
fn decompress(
    origin: &Origin,
    head: &[u8],
    limit: usize,
    cancel: &AtomicBool,
) -> io::Result<Vec<u8>> {
    let codec = compress::detect(head);
    let probe = limit < 1024;
    let (bytes, stop, result) = compress::decode(origin, codec, limit, cancel)?;
    match (stop, result) {
        (Some(Stop::Canceled), _) => Err(super::canceled()),
        (Some(Stop::Full), _) if !probe => Err(io::Error::other(format!(
            "too large to show (over {} uncompressed)",
            crate::browser::human_size(limit as u64)
        ))),
        (None, Err(e)) if !probe => match codec {
            Some(c) => Err(super::invalid(format!(
                "{} data can't be decompressed: {e}",
                c.label()
            ))),
            None => Err(e),
        },
        _ => Ok(bytes),
    }
}

pub fn load(origin: &Origin, cancel: &AtomicBool) -> io::Result<Contents> {
    let head = super::read_up_to(&mut origin.reader()?, 16);
    if !might_be(&head) {
        return Err(super::invalid("not an R file"));
    }
    let bytes = decompress(
        origin,
        &head,
        crate::archive::MAX_IN_MEMORY as usize,
        cancel,
    )?;
    let (workspace, stream) = match bytes
        .strip_prefix(b"RDX2\n")
        .or_else(|| bytes.strip_prefix(b"RDX3\n"))
    {
        Some(rest) => (true, rest),
        None => (false, &bytes[..]),
    };
    let obj = parse(stream, cancel)?;
    if !workspace {
        return Ok(contents(&obj, "x", origin));
    }
    // A workspace is a pairlist of its objects, by name.
    let named: Vec<(String, Arc<Obj>)> = match &obj.data {
        Data::Pairs(p) => p
            .iter()
            .map(|(t, o)| (t.clone().unwrap_or_default(), o.clone()))
            .collect(),
        Data::Null => Vec::new(),
        _ => return Err(super::invalid("not a readable R workspace")),
    };
    if let [(name, o)] = &named[..] {
        return Ok(contents(o, name, origin));
    }
    let summary = format!(
        "R workspace: {}",
        super::plural(named.len(), "object", "objects")
    );
    Ok(listed(summary, named, origin))
}

/// Parses R's XDR serialization of one object.
fn parse(b: &[u8], cancel: &AtomicBool) -> io::Result<Arc<Obj>> {
    let b = b
        .strip_prefix(b"X\n")
        .ok_or_else(|| super::invalid("lyst reads only R's binary (XDR) format"))?;
    let mut r = Reader {
        b,
        pos: 0,
        refs: Vec::new(),
        depth: 0,
        items: 0,
        cancel,
    };
    let version = r.int()?;
    r.int()?; // R version that wrote it
    r.int()?; // oldest R version that can read it
    if version == 3 {
        let n = r.count(1)?;
        r.take(n)?; // native encoding
    } else if version != 2 {
        return Err(super::invalid(format!(
            "R serialization version {version} isn't supported"
        )));
    }
    r.item()
}

/// A copy of an object's top level, sharing its children.
fn shallow(d: &Data) -> Data {
    match d {
        Data::List(v) => Data::List(v.clone()),
        Data::Pairs(v) => Data::Pairs(v.clone()),
        Data::Other(s) => Data::Other(s),
        _ => Data::Other("object"),
    }
}

// SEXP types, and the serialization's special codes.
const NILSXP: i32 = 0;
const SYMSXP: i32 = 1;
const LISTSXP: i32 = 2;
const CLOSXP: i32 = 3;
const ENVSXP: i32 = 4;
const PROMSXP: i32 = 5;
const LANGSXP: i32 = 6;
const SPECIALSXP: i32 = 7;
const BUILTINSXP: i32 = 8;
const CHARSXP: i32 = 9;
const LGLSXP: i32 = 10;
const INTSXP: i32 = 13;
const REALSXP: i32 = 14;
const CPLXSXP: i32 = 15;
const STRSXP: i32 = 16;
const DOTSXP: i32 = 17;
const VECSXP: i32 = 19;
const EXPRSXP: i32 = 20;
const BCODESXP: i32 = 21;
const EXTPTRSXP: i32 = 22;
const WEAKREFSXP: i32 = 23;
const RAWSXP: i32 = 24;
const S4SXP: i32 = 25;
const ALTREP_SXP: i32 = 238;
const ATTRLISTSXP: i32 = 239;
const ATTRLANGSXP: i32 = 240;
const BASEENV_SXP: i32 = 241;
const EMPTYENV_SXP: i32 = 242;
const BCREPREF: i32 = 243;
const BCREPDEF: i32 = 244;
const GENERICREFSXP: i32 = 245;
const CLASSREFSXP: i32 = 246;
const PERSISTSXP: i32 = 247;
const PACKAGESXP: i32 = 248;
const NAMESPACESXP: i32 = 249;
const BASENAMESPACE_SXP: i32 = 250;
const MISSINGARG_SXP: i32 = 251;
const UNBOUNDVALUE_SXP: i32 = 252;
const GLOBALENV_SXP: i32 = 253;
const NILVALUE_SXP: i32 = 254;
const REFSXP: i32 = 255;

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
    /// Objects later ones can refer back to: symbols, environments, ...
    refs: Vec<Arc<Obj>>,
    depth: usize,
    /// Objects read so far, to check for cancel now and then.
    items: usize,
    cancel: &'a AtomicBool,
}

fn truncated() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "the R file is cut short")
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.b.len())
            .ok_or_else(truncated)?;
        let s = &self.b[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn int(&mut self) -> io::Result<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn real(&mut self) -> io::Result<f64> {
        Ok(f64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    /// A vector's length, refused if its `size`-byte elements couldn't fit
    /// in what's left (so a corrupt length can't allocate wildly).
    fn count(&mut self, size: usize) -> io::Result<usize> {
        let n = match self.int()? {
            -1 => {
                let hi = self.int()? as u32 as u64;
                let lo = self.int()? as u32 as u64;
                hi << 32 | lo
            }
            n if n < 0 => return Err(super::invalid("not a readable R file (negative length)")),
            n => n as u64,
        };
        let room = (self.b.len() - self.pos) as u64;
        if n.saturating_mul(size as u64) > room {
            return Err(truncated());
        }
        Ok(n as usize)
    }

    fn item(&mut self) -> io::Result<Arc<Obj>> {
        let flags = self.int()?;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(super::invalid("the R object is nested too deeply to show"));
        }
        self.items += 1;
        if self.items.is_multiple_of(4096) && self.cancel.load(Relaxed) {
            return Err(super::canceled());
        }
        let r = self.item_with(flags);
        self.depth -= 1;
        r
    }

    fn item_with(&mut self, flags: i32) -> io::Result<Arc<Obj>> {
        let ty = flags & 0xff;
        let has_attr = flags & (1 << 9) != 0;
        let other = |s: &'static str| {
            Arc::new(Obj {
                data: Data::Other(s),
                attrs: Vec::new(),
            })
        };
        let data = match ty {
            NILVALUE_SXP | NILSXP => return Ok(Arc::new(Obj::default())),
            EMPTYENV_SXP | BASEENV_SXP | GLOBALENV_SXP => return Ok(other("environment")),
            UNBOUNDVALUE_SXP | MISSINGARG_SXP => return Ok(other("missing argument")),
            BASENAMESPACE_SXP => return Ok(other("namespace")),
            REFSXP => {
                let i = match flags >> 8 {
                    0 => self.int()?,
                    i => i,
                };
                let i = usize::try_from(i).ok().and_then(|i| i.checked_sub(1));
                return i
                    .and_then(|i| self.refs.get(i).cloned())
                    .ok_or_else(|| super::invalid("not a readable R file (bad reference)"));
            }
            PERSISTSXP | PACKAGESXP | NAMESPACESXP => {
                self.string_vec()?;
                let o = other(if ty == PACKAGESXP {
                    "package environment"
                } else {
                    "namespace"
                });
                self.refs.push(o.clone());
                return Ok(o);
            }
            SYMSXP => {
                let name = match &self.item()?.data {
                    Data::Char(s) => s.clone().unwrap_or_default(),
                    _ => String::new(),
                };
                let o = Arc::new(Obj {
                    data: Data::Sym(name),
                    attrs: Vec::new(),
                });
                self.refs.push(o.clone());
                return Ok(o);
            }
            ENVSXP => {
                self.int()?; // locked
                let o = other("environment");
                self.refs.push(o.clone());
                for _ in 0..4 {
                    self.item()?; // enclosure, frame, hash table, attributes
                }
                return Ok(o);
            }
            LISTSXP | LANGSXP | CLOSXP | PROMSXP | DOTSXP => return self.pairlist(flags),
            ALTREP_SXP => {
                let info = self.item()?;
                let state = self.item()?;
                let attr = self.item()?;
                return Ok(Arc::new(Obj {
                    data: altrep(&info, &state)?,
                    attrs: attr_list(&attr),
                }));
            }
            EXTPTRSXP => {
                self.refs.push(other("external pointer"));
                self.item()?;
                self.item()?;
                Data::Other("external pointer")
            }
            WEAKREFSXP => {
                self.refs.push(other("weak reference"));
                Data::Other("weak reference")
            }
            SPECIALSXP | BUILTINSXP => {
                let n = self.count(1)?;
                self.take(n)?;
                Data::Other("function")
            }
            CHARSXP => match self.int()? {
                -1 => Data::Char(None),
                n if n < 0 => return Err(super::invalid("not a readable R file")),
                n => {
                    let bytes = self.take(n as usize)?;
                    // Flagged Latin-1, or unflagged text that isn't UTF-8
                    // (saved in a Latin-1 locale, as R on Windows did).
                    let latin1 = (flags >> 12) & (1 << 2) != 0;
                    let latin = || bytes.iter().map(|&b| b as char).collect();
                    Data::Char(Some(match std::str::from_utf8(bytes) {
                        Ok(s) if !latin1 => s.to_string(),
                        _ => latin(),
                    }))
                }
            },
            LGLSXP | INTSXP => {
                let n = self.count(4)?;
                let v = (0..n).map(|_| self.int()).collect::<io::Result<Vec<_>>>()?;
                if ty == LGLSXP {
                    Data::Lgl(v)
                } else {
                    Data::Int(v)
                }
            }
            REALSXP => {
                let n = self.count(8)?;
                Data::Real((0..n).map(|_| self.real()).collect::<io::Result<_>>()?)
            }
            CPLXSXP => {
                let n = self.count(16)?;
                Data::Cplx(
                    (0..n)
                        .map(|_| Ok((self.real()?, self.real()?)))
                        .collect::<io::Result<_>>()?,
                )
            }
            STRSXP => {
                let n = self.count(4)?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(match &self.item()?.data {
                        Data::Char(s) => s.clone(),
                        _ => None,
                    });
                }
                Data::Str(v)
            }
            VECSXP | EXPRSXP => {
                let n = self.count(4)?;
                Data::List((0..n).map(|_| self.item()).collect::<io::Result<_>>()?)
            }
            RAWSXP => {
                let n = self.count(1)?;
                Data::Raw(self.take(n)?.to_vec())
            }
            S4SXP => Data::Other("S4 object"),
            BCODESXP => {
                let n = self.count(0)?;
                self.bytecode(n)?;
                Data::Other("bytecode")
            }
            CLASSREFSXP | GENERICREFSXP | ATTRLISTSXP | ATTRLANGSXP | BCREPDEF | BCREPREF => {
                return Err(super::invalid(format!(
                    "not a readable R file (unexpected type {ty})"
                )));
            }
            _ => {
                return Err(super::invalid(format!(
                    "not a readable R file (unknown type {ty})"
                )));
            }
        };
        let attrs = if has_attr {
            attr_list(&*self.item()?)
        } else {
            Vec::new()
        };
        Ok(Arc::new(Obj { data, attrs }))
    }

    /// The vector of names after a package, namespace or persistent reference.
    fn string_vec(&mut self) -> io::Result<()> {
        if self.int()? != 0 {
            return Err(super::invalid("not a readable R file"));
        }
        let n = self.count(4)?;
        for _ in 0..n {
            self.item()?;
        }
        Ok(())
    }

    /// A pairlist, or a call, function or promise (which are pairlists
    /// underneath). Long pairlists are read in a loop, not by recursing.
    fn pairlist(&mut self, first: i32) -> io::Result<Arc<Obj>> {
        let ty = first & 0xff;
        let mut flags = first;
        let mut items = Vec::new();
        let mut attrs = Vec::new();
        loop {
            if flags & (1 << 9) != 0 {
                let a = attr_list(&*self.item()?);
                if items.is_empty() {
                    attrs = a;
                }
            }
            let tag = if flags & (1 << 10) != 0 {
                match &self.item()?.data {
                    Data::Sym(s) => Some(s.clone()),
                    Data::Char(s) => s.clone(),
                    _ => None,
                }
            } else {
                None
            };
            items.push((tag, self.item()?));
            let next = self.int()?;
            if next & 0xff == LISTSXP && ty == LISTSXP {
                flags = next;
                continue;
            }
            // The rest of a call or function: read, and not kept.
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return Err(super::invalid("the R object is nested too deeply to show"));
            }
            let r = self.item_with(next);
            self.depth -= 1;
            r?;
            break;
        }
        let data = match ty {
            LISTSXP => Data::Pairs(items),
            CLOSXP => Data::Other("function"),
            LANGSXP => Data::Other("call"),
            PROMSXP => Data::Other("promise"),
            _ => Data::Other("..."),
        };
        Ok(Arc::new(Obj { data, attrs }))
    }

    /// Byte-compiled code (in a function), read past.
    fn bytecode(&mut self, _reps: usize) -> io::Result<()> {
        self.item()?; // the code
        let n = self.count(4)?;
        for _ in 0..n {
            match self.int()? {
                BCODESXP => self.bytecode(0)?,
                t @ (LANGSXP | LISTSXP | BCREPDEF | BCREPREF | ATTRLANGSXP | ATTRLISTSXP) => {
                    self.bc_lang(t)?
                }
                _ => {
                    self.item()?;
                }
            }
        }
        Ok(())
    }

    fn bc_lang(&mut self, ty: i32) -> io::Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(super::invalid("the R object is nested too deeply to show"));
        }
        match ty {
            BCREPREF => {
                self.int()?;
            }
            BCREPDEF | LANGSXP | LISTSXP | ATTRLANGSXP | ATTRLISTSXP => {
                let ty = if ty == BCREPDEF {
                    self.int()?; // position
                    self.int()?
                } else {
                    ty
                };
                if ty == ATTRLANGSXP || ty == ATTRLISTSXP {
                    self.item()?;
                }
                self.item()?; // tag
                let car = self.int()?;
                self.bc_lang(car)?;
                let cdr = self.int()?;
                self.bc_lang(cdr)?;
            }
            _ => {
                self.item()?;
            }
        }
        self.depth -= 1;
        Ok(())
    }
}

/// Attributes from the pairlist they're stored as.
fn attr_list(o: &Obj) -> Vec<(String, Arc<Obj>)> {
    match &o.data {
        Data::Pairs(p) => p
            .iter()
            .map(|(t, v)| (t.clone().unwrap_or_default(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// The values of a compact or wrapped vector (R 3.5 and later saves
/// `1:n` and some others this way).
fn altrep(info: &Obj, state: &Obj) -> io::Result<Data> {
    let class = match &info.data {
        Data::Pairs(p) => match p.first().map(|(_, o)| &o.data) {
            Some(Data::Sym(s)) => s.as_str(),
            _ => "",
        },
        _ => "",
    };
    let unsupported = || super::invalid(format!("lyst can't read R's {class} vectors"));
    let seq = |v: &[f64]| -> io::Result<(usize, f64, f64)> {
        match v {
            [n, start, by] if *n >= 0.0 && *n <= (1u64 << 40) as f64 => {
                Ok((*n as usize, *start, *by))
            }
            _ => Err(unsupported()),
        }
    };
    Ok(match class {
        "compact_intseq" => match &state.data {
            Data::Real(v) => {
                let (n, start, by) = seq(v)?;
                Data::Int((0..n).map(|i| (start + by * i as f64) as i32).collect())
            }
            Data::Int(v) if v.len() == 3 => {
                let (n, start, by) = (v[0].max(0) as usize, v[1], v[2]);
                Data::Int(
                    (0..n)
                        .map(|i| start.wrapping_add(by.wrapping_mul(i as i32)))
                        .collect(),
                )
            }
            _ => return Err(unsupported()),
        },
        "compact_realseq" => match &state.data {
            Data::Real(v) => {
                let (n, start, by) = seq(v)?;
                Data::Real((0..n).map(|i| start + by * i as f64).collect())
            }
            _ => return Err(unsupported()),
        },
        c if c.starts_with("wrap_") => match &state.data {
            // The wrapped vector, then metadata.
            Data::Pairs(v) if !v.is_empty() => copy(&v[0].1.data),
            Data::List(v) if !v.is_empty() => copy(&v[0].data),
            _ => return Err(unsupported()),
        },
        "deferred_string" => {
            // Numbers to be turned into strings when first used.
            let arg = match &state.data {
                Data::Pairs(p) => p.first().map(|(_, o)| o.clone()),
                _ => None,
            };
            let arg = arg.ok_or_else(unsupported)?;
            Data::Str(cells(&arg, length(&arg)).into_iter().map(Some).collect())
        }
        _ => return Err(unsupported()),
    })
}

fn copy(d: &Data) -> Data {
    match d {
        Data::Lgl(v) => Data::Lgl(v.clone()),
        Data::Int(v) => Data::Int(v.clone()),
        Data::Real(v) => Data::Real(v.clone()),
        Data::Cplx(v) => Data::Cplx(v.clone()),
        Data::Str(v) => Data::Str(v.clone()),
        Data::Raw(v) => Data::Raw(v.clone()),
        Data::List(v) => Data::List(v.clone()),
        other => shallow(other),
    }
}

// -------------------------------------------------------------- showing

fn attr<'a>(o: &'a Obj, name: &str) -> Option<&'a Obj> {
    o.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| &**v)
}

fn strings(o: Option<&Obj>) -> Vec<String> {
    match o.map(|o| &o.data) {
        Some(Data::Str(v)) => v
            .iter()
            .map(|s| s.clone().unwrap_or_else(|| "NA".into()))
            .collect(),
        _ => Vec::new(),
    }
}

fn class(o: &Obj) -> Vec<String> {
    strings(attr(o, "class"))
}

fn inherits(o: &Obj, c: &str) -> bool {
    class(o).iter().any(|x| x == c)
}

fn length(o: &Obj) -> usize {
    match &o.data {
        Data::Lgl(v) | Data::Int(v) => v.len(),
        Data::Real(v) => v.len(),
        Data::Cplx(v) => v.len(),
        Data::Str(v) => v.len(),
        Data::Raw(v) => v.len(),
        Data::List(v) => v.len(),
        Data::Pairs(v) => v.len(),
        Data::Null => 0,
        _ => 1,
    }
}

/// Its dimensions, if it has them and they match its length.
fn dims(o: &Obj) -> Vec<usize> {
    let d: Vec<usize> = match attr(o, "dim").map(|d| &d.data) {
        Some(Data::Int(v)) => v.iter().map(|&n| n.max(0) as usize).collect(),
        Some(Data::Real(v)) => v.iter().map(|&n| n.max(0.0) as usize).collect(),
        _ => Vec::new(),
    };
    let product = d.iter().try_fold(1usize, |a, &n| a.checked_mul(n));
    if product == Some(length(o)) {
        d
    } else {
        Vec::new()
    }
}

/// What R's `class()` would say.
fn class_name(o: &Obj) -> String {
    if let Some(c) = class(o).first() {
        return c.clone();
    }
    match (dims(o).len(), &o.data) {
        (2, _) => "matrix".into(),
        (n, _) if n > 0 => "array".into(),
        (_, Data::Null) => "NULL".into(),
        (_, Data::Lgl(_)) => "logical".into(),
        (_, Data::Int(_)) => "integer".into(),
        (_, Data::Real(_)) => "numeric".into(),
        (_, Data::Cplx(_)) => "complex".into(),
        (_, Data::Str(_) | Data::Char(_)) => "character".into(),
        (_, Data::Raw(_)) => "raw".into(),
        (_, Data::List(_)) => "list".into(),
        (_, Data::Pairs(_)) => "pairlist".into(),
        (_, Data::Sym(_)) => "name".into(),
        (_, Data::Other(s)) => s.to_string(),
    }
}

fn is_frame(o: &Obj) -> bool {
    matches!(o.data, Data::List(_)) && inherits(o, "data.frame")
}

/// A data frame's row count, and its row names unless they're 1, 2, ...
fn frame_rows(o: &Obj) -> (usize, Option<Vec<String>>) {
    match attr(o, "row.names").map(|r| &r.data) {
        // Automatic row names are stored compactly as c(NA, -n).
        Some(Data::Int(v)) if v.len() == 2 && v[0] == NA_INT => {
            (v[1].unsigned_abs() as usize, None)
        }
        Some(Data::Int(v)) => {
            let automatic = v.iter().enumerate().all(|(i, &x)| x as i64 == i as i64 + 1);
            (
                v.len(),
                (!automatic).then(|| v.iter().map(|x| x.to_string()).collect()),
            )
        }
        Some(Data::Str(v)) => {
            // "1", "2", ... as text (written so by some tools) is numbering too.
            let automatic = v
                .iter()
                .enumerate()
                .all(|(i, s)| s.as_deref() == Some(&(i + 1).to_string()));
            (
                v.len(),
                (!automatic).then(|| {
                    v.iter()
                        .map(|s| s.clone().unwrap_or_else(|| "NA".into()))
                        .collect()
                }),
            )
        }
        _ => match &o.data {
            Data::List(cols) => (cols.first().map_or(0, |c| length(c)), None),
            _ => (0, None),
        },
    }
}

/// Its size: "150 × 5" for a data frame or matrix, else its length.
fn size(o: &Obj) -> String {
    if is_frame(o) {
        let cols = length(o);
        return format!("{} × {cols}", frame_rows(o).0);
    }
    let d = dims(o);
    if !d.is_empty() {
        return d
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(" × ");
    }
    match o.data {
        Data::Other(_) | Data::Sym(_) => String::new(),
        _ => length(o).to_string(),
    }
}

/// The values of a vector as text, `n` of them (a data frame column's
/// length). Lists show a summary of each element.
fn cells(o: &Obj, n: usize) -> Vec<String> {
    let na = || "NA".to_string();
    let mut v: Vec<String> = if inherits(o, "factor")
        && let Data::Int(codes) = &o.data
    {
        let levels = strings(attr(o, "levels"));
        let level = |c: i32| {
            usize::try_from(c)
                .ok()
                .and_then(|c| levels.get(c.checked_sub(1)?).cloned())
        };
        codes.iter().map(|&c| level(c).unwrap_or_else(na)).collect()
    } else if inherits(o, "Date") {
        let days: Vec<Option<f64>> = match &o.data {
            Data::Real(v) => v.iter().map(|&x| x.is_finite().then_some(x)).collect(),
            Data::Int(v) => v
                .iter()
                .map(|&x| (x != NA_INT).then_some(x as f64))
                .collect(),
            _ => Vec::new(),
        };
        let epoch = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
        days.iter()
            .map(|d| {
                d.and_then(|d| chrono::Duration::try_days(d.floor() as i64))
                    .and_then(|d| epoch.checked_add_signed(d))
                    .map_or_else(na, |d| d.to_string())
            })
            .collect()
    } else if inherits(o, "POSIXct") {
        let tz = strings(attr(o, "tzone"))
            .into_iter()
            .next()
            .unwrap_or_default();
        let secs: Vec<Option<f64>> = match &o.data {
            Data::Real(v) => v.iter().map(|&x| x.is_finite().then_some(x)).collect(),
            Data::Int(v) => v
                .iter()
                .map(|&x| (x != NA_INT).then_some(x as f64))
                .collect(),
            _ => Vec::new(),
        };
        secs.iter()
            .map(|s| s.map_or_else(na, |s| datetime(s, &tz)))
            .collect()
    } else if inherits(o, "integer64")
        && let Data::Real(v) = &o.data
    {
        // bit64 stores 64-bit integers in a double's bits.
        v.iter()
            .map(|x| match x.to_bits() as i64 {
                i64::MIN => na(),
                i => i.to_string(),
            })
            .collect()
    } else {
        match &o.data {
            Data::Lgl(v) => v
                .iter()
                .map(|&x| match x {
                    NA_INT => na(),
                    0 => "FALSE".into(),
                    _ => "TRUE".into(),
                })
                .collect(),
            Data::Int(v) => v
                .iter()
                .map(|&x| if x == NA_INT { na() } else { x.to_string() })
                .collect(),
            Data::Real(v) => v.iter().map(|&x| real(x)).collect(),
            Data::Cplx(v) => v
                .iter()
                .map(|&(re, im)| {
                    if is_na_real(re) || is_na_real(im) {
                        return na();
                    }
                    let im_s = real(im.abs());
                    format!("{}{}{im_s}i", real(re), if im < 0.0 { "-" } else { "+" })
                })
                .collect(),
            Data::Str(v) => v.iter().map(|s| s.clone().unwrap_or_else(na)).collect(),
            Data::Raw(v) => v.iter().map(|b| format!("{b:02x}")).collect(),
            Data::List(v) => v.iter().map(|e| summary(e)).collect(),
            Data::Pairs(v) => v.iter().map(|(_, e)| summary(e)).collect(),
            Data::Null => Vec::new(),
            _ => vec![summary(o)],
        }
    };
    v.resize(n, String::new());
    v
}

fn real(x: f64) -> String {
    if is_na_real(x) {
        "NA".into()
    } else {
        super::number(x)
    }
}

/// A POSIXct time: in local time if it was saved without a zone, as R
/// shows it, else in UTC, saying so (lyst has no time zone database).
fn datetime(secs: f64, tz: &str) -> String {
    let whole = secs.floor();
    let nanos = ((secs - whole) * 1e9).round().min(999_999_999.0) as u32;
    let Some(t) = chrono::DateTime::from_timestamp(whole as i64, nanos) else {
        return "NA".into();
    };
    let fmt = if nanos == 0 {
        "%Y-%m-%d %H:%M:%S"
    } else {
        "%Y-%m-%d %H:%M:%S%.3f"
    };
    match tz {
        "" => t.with_timezone(&chrono::Local).format(fmt).to_string(),
        "GMT" => format!("{} GMT", t.format(fmt)),
        _ => format!("{} UTC", t.format(fmt)),
    }
}

/// An element of a list, in a cell: its value if it's a single one, else
/// what it is.
fn summary(o: &Obj) -> String {
    let atomic = matches!(
        o.data,
        Data::Lgl(_) | Data::Int(_) | Data::Real(_) | Data::Cplx(_) | Data::Str(_) | Data::Raw(_)
    );
    if atomic && length(o) == 1 && dims(o).is_empty() {
        return cells(o, 1).remove(0);
    }
    match size(o) {
        s if s.is_empty() => format!("<{}>", class_name(o)),
        s => format!("<{} {s}>", class_name(o)),
    }
}

/// How `obj`, named `name`, is shown: a table, a listing of its elements,
/// or a line saying what it is.
pub(crate) fn contents(obj: &Arc<Obj>, name: &str, origin: &Origin) -> Contents {
    let what = |kind: String| format!("R {kind} {name}");
    if is_frame(obj) {
        return table(frame(obj), &what(class_name(obj)));
    }
    let d = dims(obj);
    let atomic = matches!(
        obj.data,
        Data::Lgl(_) | Data::Int(_) | Data::Real(_) | Data::Cplx(_) | Data::Str(_) | Data::Raw(_)
    );
    if d.len() == 2 && (atomic || matches!(obj.data, Data::List(_))) {
        return table(matrix(obj, d[0], d[1]), &what(class_name(obj)));
    }
    if atomic {
        let n = length(obj);
        let b = if d.len() > 2 {
            array(obj, &d)
        } else {
            let mut names = strings(attr(obj, "names"));
            if let (1, Some(Data::List(dn))) = (d.len(), attr(obj, "dimnames").map(|a| &a.data)) {
                // A one-dimensional array's names are its dimnames.
                names = strings(dn.first().map(|n| &**n));
            }
            let mut b = if names.is_empty() {
                Builder::new([name])
            } else {
                Builder::new(["name", name])
            };
            for (i, v) in cells(obj, n).into_iter().enumerate() {
                let more = if names.is_empty() {
                    b.row([v])
                } else {
                    b.row([names.get(i).cloned().unwrap_or_default(), v])
                };
                if !more {
                    break;
                }
            }
            b
        };
        return table(b, &what(class_name(obj)));
    }
    if matches!(obj.data, Data::Other("S4 object")) {
        // An S4 object's slots are its attributes.
        let slots: Vec<(String, Arc<Obj>)> = obj
            .attrs
            .iter()
            .filter(|(n, _)| n != "class")
            .map(|(n, o)| (format!("@{n}"), o.clone()))
            .collect();
        let summary = format!(
            "R {} {name} (S4): {}",
            class_name(obj),
            super::plural(slots.len(), "slot", "slots")
        );
        return listed(summary, slots, origin);
    }
    let elements: Option<Vec<Arc<Obj>>> = match &obj.data {
        Data::List(v) => Some(v.clone()),
        Data::Pairs(v) => Some(v.iter().map(|(_, o)| o.clone()).collect()),
        _ => None,
    };
    if let Some(elements) = elements {
        let mut names = strings(attr(obj, "names"));
        if let Data::Pairs(v) = &obj.data {
            names = v
                .iter()
                .map(|(t, _)| t.clone().unwrap_or_default())
                .collect();
        }
        let named = elements
            .into_iter()
            .enumerate()
            .map(|(i, o)| {
                let n = names
                    .get(i)
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("[[{}]]", i + 1));
                (n, o)
            })
            .collect::<Vec<_>>();
        let summary = format!(
            "R {} {name}: {}",
            class_name(obj),
            super::plural(named.len(), "element", "elements")
        );
        return listed(summary, named, origin);
    }
    let text = match &obj.data {
        Data::Null => format!("{name} is NULL\n"),
        Data::Sym(s) => format!("{name} is the R name `{s}`\n"),
        _ => format!(
            "{name} is an R {}, which lyst doesn't show\n",
            class_name(obj)
        ),
    };
    Contents::Bytes(text.into_bytes())
}

fn table(b: Builder, what: &str) -> Contents {
    Contents::Table(Arc::new(b.finish("R", what)))
}

/// A listing of named objects, which Enter opens.
fn listed(summary: String, named: Vec<(String, Arc<Obj>)>, origin: &Origin) -> Contents {
    let mut listing = Listing::new(summary, "Class\tSize\tName");
    for (name, o) in &named {
        listing.row(&[&class_name(o), &size(o)], name);
    }
    let parts = Parts::R(named.into_iter().map(|(_, o)| o).collect());
    listing.finish(Kind::R, origin, parts)
}

fn frame(o: &Obj) -> Builder {
    let Data::List(cols) = &o.data else {
        unreachable!()
    };
    let (n, row_names) = frame_rows(o);
    // No more rows than the columns have values (or row names, when
    // there are no columns), whatever the row names claim.
    let longest = cols.iter().map(|c| length(c)).max().unwrap_or(n);
    let n = n
        .min(longest)
        .min(row_names.as_ref().map_or(usize::MAX, |r| r.len()));
    let names = strings(attr(o, "names"));
    let header = row_names
        .is_some()
        .then(String::new)
        .into_iter()
        .chain((0..cols.len()).map(|i| {
            names
                .get(i)
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("V{}", i + 1))
        }));
    let mut b = Builder::new(header);
    let columns: Vec<Vec<String>> = cols.iter().map(|c| cells(c, n)).collect();
    for r in 0..n {
        let label = row_names.as_ref().map(|names| names[r].clone());
        if !b.row(
            label
                .into_iter()
                .chain(columns.iter().map(|c| c[r].clone())),
        ) {
            break;
        }
    }
    b
}

fn matrix(o: &Obj, rows: usize, cols: usize) -> Builder {
    let values = cells(o, rows * cols);
    let (row_names, col_names) = match attr(o, "dimnames").map(|d| &d.data) {
        Some(Data::List(v)) if v.len() == 2 => (strings(Some(&v[0])), strings(Some(&v[1]))),
        _ => (Vec::new(), Vec::new()),
    };
    let labeled = !row_names.is_empty();
    let header = labeled
        .then(String::new)
        .into_iter()
        .chain((0..cols).map(|c| {
            col_names
                .get(c)
                .cloned()
                .unwrap_or_else(|| format!("[,{}]", c + 1))
        }));
    let mut b = Builder::new(header);
    for r in 0..rows {
        let label = labeled.then(|| row_names.get(r).cloned().unwrap_or_default());
        // Column-major: element (r, c) is at r + c × rows.
        if !b.row(
            label
                .into_iter()
                .chain((0..cols).map(|c| values[r + c * rows].clone())),
        ) {
            break;
        }
    }
    b
}

/// An array of three or more dimensions: one row per element, with its index.
fn array(o: &Obj, d: &[usize]) -> Builder {
    let n: usize = d.iter().product();
    let mut b = Builder::new(["index", "value"]);
    for (i, v) in cells(o, n).into_iter().enumerate() {
        let mut rem = i;
        let idx: Vec<String> = d
            .iter()
            .map(|&k| {
                let x = rem % k.max(1) + 1;
                rem /= k.max(1);
                x.to_string()
            })
            .collect();
        if !b.row([format!("[{}]", idx.join(",")), v]) {
            break;
        }
    }
    b
}

#[cfg(test)]
pub(crate) mod tests {
    //! Serialized objects are written here the way R writes them, so the
    //! tests don't need R; samples/ has files R itself wrote.
    use super::*;
    use std::io::Write;

    pub struct W(pub Vec<u8>);

    impl W {
        pub fn rds() -> W {
            let mut w = W(b"X\n".to_vec());
            w.int(3).int(0x040400).int(0x030500).int(5);
            w.0.extend(b"UTF-8");
            w
        }
        pub fn int(&mut self, i: i32) -> &mut W {
            self.0.extend(i.to_be_bytes());
            self
        }
        pub fn real(&mut self, x: f64) -> &mut W {
            self.0.extend(x.to_be_bytes());
            self
        }
        fn flags(&mut self, ty: i32, attr: bool, tag: bool) -> &mut W {
            self.int(ty | if attr { 1 << 9 } else { 0 } | if tag { 1 << 10 } else { 0 })
        }
        pub fn chars(&mut self, s: Option<&str>) -> &mut W {
            self.int(CHARSXP | 1 << 15);
            match s {
                None => self.int(-1),
                Some(s) => {
                    self.int(s.len() as i32);
                    self.0.extend(s.as_bytes());
                    self
                }
            }
        }
        pub fn strs(&mut self, v: &[Option<&str>], attr: bool) -> &mut W {
            self.flags(STRSXP, attr, false).int(v.len() as i32);
            for s in v {
                self.chars(*s);
            }
            self
        }
        pub fn ints(&mut self, ty: i32, v: &[i32], attr: bool) -> &mut W {
            self.flags(ty, attr, false).int(v.len() as i32);
            for &i in v {
                self.int(i);
            }
            self
        }
        pub fn reals(&mut self, v: &[f64], attr: bool) -> &mut W {
            self.flags(REALSXP, attr, false).int(v.len() as i32);
            for &x in v {
                self.real(x);
            }
            self
        }
        /// Starts a tagged pairlist cell (an attribute) named `tag`.
        pub fn tag(&mut self, tag: &str) -> &mut W {
            self.flags(LISTSXP, false, true)
                .int(SYMSXP)
                .chars(Some(tag))
        }
        pub fn end(&mut self) -> &mut W {
            self.int(NILVALUE_SXP)
        }
        pub fn list(&mut self, n: usize, attr: bool) -> &mut W {
            self.flags(VECSXP, attr, false).int(n as i32)
        }
    }

    pub const NA_REAL: f64 = f64::from_bits(0x7ff0_0000_0000_07a2);

    /// data.frame(id = 1:3, g = factor(c("a","b","a")), x = c(1.5, NA, 3),
    /// d = as.Date(c("2024-01-01", NA, "2024-03-01")), s = c("p", NA, "r")),
    /// with 1:3 saved compactly.
    pub fn frame_rds() -> Vec<u8> {
        let mut w = W::rds();
        w.list(5, true);
        // id: compact_intseq 1:3
        w.int(ALTREP_SXP);
        w.flags(LISTSXP, false, false)
            .int(SYMSXP)
            .chars(Some("compact_intseq"));
        w.flags(LISTSXP, false, false)
            .int(SYMSXP)
            .chars(Some("base"));
        w.flags(LISTSXP, false, false)
            .ints(INTSXP, &[13], false)
            .end();
        w.reals(&[3.0, 1.0, 1.0], false);
        w.end();
        // g: factor
        w.ints(INTSXP, &[1, 2, 1], true);
        w.tag("levels").strs(&[Some("a"), Some("b")], false);
        w.tag("class").strs(&[Some("factor")], false).end();
        // x
        w.reals(&[1.5, NA_REAL, 3.0], false);
        // d: Date
        w.reals(&[19723.0, NA_REAL, 19783.0], true);
        w.tag("class").strs(&[Some("Date")], false).end();
        // s
        w.strs(&[Some("p"), None, Some("r")], false);
        // attributes: names, class, row.names
        w.tag("names").strs(
            &[Some("id"), Some("g"), Some("x"), Some("d"), Some("s")],
            false,
        );
        w.tag("class").strs(&[Some("data.frame")], false);
        w.tag("row.names").ints(INTSXP, &[NA_INT, -3], false);
        w.end();
        w.0
    }

    fn table_of(c: Contents) -> (String, String) {
        match c {
            Contents::Table(t) => (String::from_utf8(t.text.to_vec()).unwrap(), t.about.clone()),
            _ => panic!("not a table"),
        }
    }

    fn origin() -> Origin {
        Origin::Bytes(Arc::from(&b""[..]))
    }

    fn show(stream: &[u8], name: &str) -> Contents {
        let obj = parse(stream, &AtomicBool::new(false)).unwrap();
        contents(&obj, name, &origin())
    }

    #[test]
    fn data_frame_with_factor_dates_and_na() {
        let (text, about) = table_of(show(&frame_rds(), "df"));
        assert_eq!(
            text,
            "id\tg\tx\td\ts\n1\ta\t1.5\t2024-01-01\tp\n2\tb\tNA\tNA\tNA\n3\ta\t3\t2024-03-01\tr\n"
        );
        assert_eq!(about, "R data.frame df: 3 rows × 5 columns");
    }

    #[test]
    fn matrix_with_dimnames_and_named_vector() {
        let mut w = W::rds();
        w.ints(INTSXP, &[1, 2, 3, 4, 5, 6], true);
        w.tag("dim").ints(INTSXP, &[2, 3], false);
        w.tag("dimnames")
            .list(2, false)
            .strs(&[Some("r1"), Some("r2")], false)
            .strs(&[Some("a"), Some("b"), Some("c")], false);
        w.end();
        let (text, _) = table_of(show(&w.0, "m"));
        assert_eq!(text, "\ta\tb\tc\nr1\t1\t3\t5\nr2\t2\t4\t6\n");

        let mut w = W::rds();
        w.ints(LGLSXP, &[1, 0, NA_INT], true);
        w.tag("names")
            .strs(&[Some("p"), Some("q"), Some("r")], false)
            .end();
        let (text, about) = table_of(show(&w.0, "v"));
        assert_eq!(text, "name\tv\np\tTRUE\nq\tFALSE\nr\tNA\n");
        assert!(about.starts_with("R logical v"));
    }

    #[test]
    fn lists_are_listed_and_functions_described() {
        // list(a = 1:2, b = list(1), f = <environment>)
        let mut w = W::rds();
        w.list(3, true);
        w.ints(INTSXP, &[1, 2], false);
        w.list(1, false).reals(&[1.0], false);
        w.int(GLOBALENV_SXP);
        w.tag("names")
            .strs(&[Some("a"), Some("b"), Some("")], false)
            .end();
        let Contents::Listing(text, index) = show(&w.0, "l") else {
            panic!("not listed")
        };
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "# R list l: 3 elements\nClass\tSize\tName\ninteger\t2\ta\nlist\t1\tb\nenvironment\t\t[[3]]\n"
        );
        let Parts::R(objs) = &index.parts else {
            panic!()
        };
        let Contents::Bytes(b) = contents(&objs[2], "[[3]]", &origin()) else {
            panic!()
        };
        assert_eq!(b, b"[[3]] is an R environment, which lyst doesn't show\n");
    }

    #[test]
    fn workspaces_compression_and_references() {
        // save(a, b): a pairlist of two objects; b's symbol name is given
        // again by reference.
        let mut w = W(b"RDX3\n".to_vec());
        w.0.extend(&W::rds().0);
        w.tag("a").reals(&[1.0, 2.0], false);
        w.tag("b").strs(&[Some("x")], true);
        w.flags(LISTSXP, false, true)
            .int(REFSXP | 1 << 8)
            .ints(INTSXP, &[7], false);
        w.end();
        w.end();
        let dir = std::env::temp_dir().join(format!("lyst-rdata-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("ws.RData");
        std::fs::write(&plain, &w.0).unwrap();
        let gz = dir.join("ws.gz.RData");
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(&w.0).unwrap();
        std::fs::write(&gz, e.finish().unwrap()).unwrap();
        let bz = dir.join("ws.bz.RData");
        let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        e.write_all(&w.0).unwrap();
        std::fs::write(&bz, e.finish().unwrap()).unwrap();
        let xz = dir.join("ws.xz.RData");
        let mut out = Vec::new();
        lzma_rs::xz_compress(&mut &w.0[..], &mut out).unwrap();
        std::fs::write(&xz, out).unwrap();
        for p in [&plain, &gz, &bz, &xz] {
            let o = Origin::file(p).unwrap();
            assert_eq!(super::super::detect(&o), Some(Kind::R), "{}", p.display());
            let Contents::Listing(text, index) = load(&o, &AtomicBool::new(false)).unwrap() else {
                panic!()
            };
            assert_eq!(
                String::from_utf8(text).unwrap(),
                "# R workspace: 2 objects\nClass\tSize\tName\nnumeric\t2\ta\ncharacter\t1\tb\n"
            );
            let Parts::R(objs) = &index.parts else {
                panic!()
            };
            assert_eq!(objs[1].attrs[0].0, "a", "the reference names the attribute");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_probe_stops_quietly_but_too_much_is_an_error() {
        let mut big = b"X\n\0\0\0\x03".to_vec();
        big.resize(4096, 0);
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(&big).unwrap();
        let path = std::env::temp_dir().join(format!("lyst-rdata-big-{}.rds", std::process::id()));
        std::fs::write(&path, e.finish().unwrap()).unwrap();
        let o = Origin::file(&path).unwrap();
        let head = super::super::read_up_to(&mut o.reader().unwrap(), 16);
        let never = AtomicBool::new(false);
        assert!(is_r(&o, &head));
        assert_eq!(decompress(&o, &head, 16, &never).unwrap(), big[..16]);
        let err = decompress(&o, &head, 2048, &never).unwrap_err();
        assert!(err.to_string().contains("too large to show"), "{err}");
        assert_eq!(decompress(&o, &head, 8192, &never).unwrap(), big);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn broken_input_is_an_error() {
        let rds = frame_rds();
        for cut in [3, 20, rds.len() / 2, rds.len() - 1] {
            assert!(
                parse(&rds[..cut], &AtomicBool::new(false)).is_err(),
                "cut at {cut}"
            );
        }
        // A length larger than the file.
        let mut w = W::rds();
        w.int(REALSXP).int(i32::MAX);
        assert!(
            parse(&w.0, &AtomicBool::new(false))
                .unwrap_err()
                .to_string()
                .contains("cut short")
        );
        // Nesting too deep.
        let mut w = W::rds();
        for _ in 0..1000 {
            w.list(1, false);
        }
        w.end();
        assert!(
            parse(&w.0, &AtomicBool::new(false))
                .unwrap_err()
                .to_string()
                .contains("too deeply")
        );
        assert!(!is_r_stream(b"X\n\0\0\0\x09"));
    }
}
