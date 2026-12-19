//! Syntax highlighting with syntect, using bat's syntax and theme collection.

use crate::doc::Document;
use crossterm::style::Color;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use syntect::highlighting::{
    FontStyle, HighlightIterator, HighlightState, Highlighter, Theme, ThemeSet,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxDefinition, SyntaxReference, SyntaxSet};
use two_face::theme::EmbeddedLazyThemeSet;

/// Lines per parser checkpoint.
const STRIDE: usize = 256;
/// How far back (in chunks) to look for an exact parser state before starting
/// fresh. Starting fresh is usually right, since most syntaxes resynchronize
/// at line starts; long block comments or strings may be off until scrolled through.
const MAX_CATCHUP: usize = 16;
/// Lines longer than this (e.g. minified files) are shown unhighlighted.
const MAX_LINE: usize = 16 * 1024;
const MAX_CACHED_CHUNKS: usize = 256;
/// Most parser checkpoints kept: about a million lines' worth. Past that the
/// ones furthest from where you are go, so reading a huge file from end to
/// end doesn't keep a checkpoint for every 256 lines of it.
const MAX_CHECKPOINTS: usize = 4096;

/// Where user additions live: `$LYST_CONFIG_DIR`, else `$XDG_CONFIG_HOME/lyst`,
/// else `~/.config/lyst`. Syntaxes go in `syntaxes/`, themes in `themes/`.
pub fn config_dir() -> Option<PathBuf> {
    let var = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("LYST_CONFIG_DIR")
        .or_else(|| var("XDG_CONFIG_HOME").map(|d| d.join("lyst")))
        .or_else(|| crate::paths::home().map(|h| h.join(".config").join("lyst")))
}

/// Themes loaded from `.tmTheme` files in the config directory.
struct UserThemes {
    /// (name from the file stem, file, theme)
    themes: Vec<(String, PathBuf, &'static Theme)>,
    errors: Vec<String>,
}

impl UserThemes {
    fn load(dir: Option<&Path>) -> Self {
        let mut out = UserThemes {
            themes: Vec::new(),
            errors: Vec::new(),
        };
        let Some(dir) = dir else { return out };
        // Themes may sit in themes/ or next to the syntaxes that use them.
        let files = files_with_ext(&dir.join("themes"), "tmTheme")
            .into_iter()
            .chain(files_with_ext(&dir.join("syntaxes"), "tmTheme"));
        for path in files {
            match ThemeSet::get_theme(&path) {
                // Leaked deliberately: themes live for the whole run.
                Ok(t) => out.themes.push((stem(&path), path, Box::leak(Box::new(t)))),
                Err(e) => out.errors.push(format!("{}: {e}", path.display())),
            }
        }
        out
    }

    fn find(&self, name: &str) -> Option<&'static Theme> {
        self.themes
            .iter()
            .find(|(n, ..)| n.eq_ignore_ascii_case(name))
            .map(|t| t.2)
    }
}

fn user_themes() -> &'static UserThemes {
    static U: OnceLock<UserThemes> = OnceLock::new();
    U.get_or_init(|| UserThemes::load(config_dir().as_deref()))
}

/// The syntax set: bat's collection plus any user `.sublime-syntax` files.
struct Assets {
    syntaxes: SyntaxSet,
    /// Syntax name -> theme requested by its `.sublime-settings` `color_scheme`.
    syntax_themes: HashMap<String, &'static Theme>,
    /// (syntax name, file) for each user syntax.
    user_syntaxes: Vec<(String, PathBuf)>,
    errors: Vec<String>,
}

impl Assets {
    fn load(dir: Option<&Path>, themes: &UserThemes) -> Self {
        let base = two_face::syntax::extra_newlines();
        let files = dir
            .map(|d| files_with_ext(&d.join("syntaxes"), "sublime-syntax"))
            .unwrap_or_default();
        let mut a = Assets {
            syntaxes: SyntaxSet::new(),
            syntax_themes: HashMap::new(),
            user_syntaxes: Vec::new(),
            errors: Vec::new(),
        };
        if files.is_empty() {
            a.syntaxes = base;
            return a;
        }
        // Added after the built-ins, so user syntaxes win when both claim an extension.
        let mut builder = base.into_builder();
        let mut wanted = Vec::new();
        for path in files {
            let def = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| {
                    SyntaxDefinition::load_from_str(&text, true, Some(&stem(&path)))
                        .map_err(|e| e.to_string())
                });
            match def {
                Ok(mut def) => {
                    // Some syntaxes (biosyntax among them) write extensions as ".fa".
                    for e in &mut def.file_extensions {
                        if let Some(bare) = e.strip_prefix('.') {
                            *e = bare.to_string();
                        }
                    }
                    if let Some(scheme) = color_scheme(&path.with_extension("sublime-settings")) {
                        wanted.push((def.name.clone(), scheme));
                    }
                    a.user_syntaxes.push((def.name.clone(), path));
                    builder.add(def);
                }
                Err(e) => a.errors.push(format!("{}: {e}", path.display())),
            }
        }
        a.syntaxes = builder.build();
        for (syntax, scheme) in wanted {
            match themes.find(&scheme) {
                Some(t) => {
                    a.syntax_themes.insert(syntax, t);
                }
                None => a
                    .errors
                    .push(format!("{syntax}: color scheme '{scheme}' not found")),
            }
        }
        a
    }
}

fn assets() -> &'static Assets {
    static A: OnceLock<Assets> = OnceLock::new();
    A.get_or_init(|| Assets::load(config_dir().as_deref(), user_themes()))
}

fn syntaxes() -> &'static SyntaxSet {
    &assets().syntaxes
}

fn themes() -> &'static EmbeddedLazyThemeSet {
    static T: OnceLock<EmbeddedLazyThemeSet> = OnceLock::new();
    T.get_or_init(two_face::theme::extra)
}

/// Reads `"color_scheme": "Packages/X/Name.tmTheme"` from a Sublime settings
/// file (JSON with comments) and returns `Name`.
fn color_scheme(settings: &Path) -> Option<String> {
    let text = std::fs::read_to_string(settings).ok()?;
    text.lines()
        .map(str::trim_start)
        .filter(|l| !l.starts_with("//"))
        .find_map(|l| l.strip_prefix("\"color_scheme\""))
        .and_then(|rest| rest.split('"').nth(1))
        .map(|v| stem(Path::new(v)))
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Files under `dir` (recursively) with extension `ext`, sorted.
fn files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, ext: &str, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 8 {
                walk(&p, ext, depth + 1, out);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, ext, 0, &mut out);
    out.sort();
    out
}

/// Loads the syntax definitions so the first highlighted file opens quickly.
pub fn preload() {
    syntaxes();
}

/// Every theme: its name, the file it came from (user themes), and the theme.
fn all_themes() -> Vec<(String, Option<&'static Path>, &'static Theme)> {
    let mut all: Vec<_> = EmbeddedLazyThemeSet::theme_names()
        .iter()
        .map(|&t| (t.as_name().to_string(), None, themes().get(t)))
        .collect();
    all.extend(
        user_themes()
            .themes
            .iter()
            .map(|(n, p, t)| (n.clone(), Some(p.as_path()), *t)),
    );
    all
}

/// The theme used when none is chosen: the terminal's own palette.
const DEFAULT_THEME: &str = "ansi";

/// The theme called `name`: a user theme, else a built-in one.
fn find_theme(name: &str) -> Option<&'static Theme> {
    let embedded = || {
        let t = EmbeddedLazyThemeSet::theme_names()
            .iter()
            .copied()
            .find(|t| t.as_name() == name)?;
        Some(themes().get(t))
    };
    user_themes().find(name).or_else(embedded)
}

/// A theme the picker offers.
pub struct ThemeChoice {
    pub name: String,
    /// The file a user theme came from; None for built-in themes.
    pub path: Option<PathBuf>,
    /// SAMPLE highlighted in the theme (built-in themes only, as in
    /// --list-themes: user themes are made for their own syntaxes).
    pub sample: Vec<Span>,
}

/// Every theme, as --list-themes lists them, with samples for the picker.
pub fn theme_choices(truecolor: bool) -> Vec<ThemeChoice> {
    all_themes()
        .into_iter()
        .map(|(name, path, theme)| ThemeChoice {
            sample: if path.is_none() {
                sample_spans(theme, truecolor)
            } else {
                Vec::new()
            },
            path: path.map(Path::to_path_buf),
            name,
        })
        .collect()
}

/// Shown beside each theme's name by --list-themes and the picker.
pub const SAMPLE: &str = r#"fn hi(n: u8) -> &str { "hi" } // ok"#;

/// SAMPLE's spans when highlighted in `theme`.
fn sample_spans(theme: &'static Theme, truecolor: bool) -> Vec<Span> {
    let cfg = HlConfig {
        enabled: true,
        theme,
        theme_name: Some(String::new()),
        force: syntaxes().find_syntax_by_extension("rs"),
        truecolor,
    };
    let doc = Document::from_bytes("sample.rs", SAMPLE.as_bytes().to_vec());
    DocHighlighter::detect(&doc, &cfg)
        .map(|mut h| h.spans(&doc, 0))
        .unwrap_or_default()
}

fn truecolor_terminal() -> bool {
    std::env::var("COLORTERM").is_ok_and(|v| v.contains("truecolor") || v.contains("24bit"))
}

/// The theme names for --list-themes, one per line. With `color`, each
/// built-in theme is followed by a line of Rust highlighted in it, as lyst
/// would show it, cut to fit `width` columns. User themes are made for their
/// own syntaxes, so they get their file instead.
pub fn list_themes(color: bool, width: usize) -> String {
    let all = all_themes();
    let name_width = all
        .iter()
        .map(|(n, ..)| n.chars().count())
        .max()
        .unwrap_or(0);
    let room = width.saturating_sub(name_width + 2);
    let mut out = String::new();
    for (name, path, theme) in all {
        out.push_str(&name);
        if color && room >= 10 && path.is_none() {
            out.push_str(&" ".repeat(name_width - name.chars().count() + 2));
            out.push_str(&sample(theme, room));
        }
        if let Some(p) = path {
            out.push_str(&format!("  ({})", p.display()));
        }
        out.push('\n');
    }
    out
}

/// SAMPLE highlighted in `theme`, with ANSI escapes, at most `max` columns.
fn sample(theme: &'static Theme, max: usize) -> String {
    use crossterm::style::{Attribute, ContentStyle, StyledContent};
    let spans = sample_spans(theme, truecolor_terminal());
    if spans.is_empty() {
        return SAMPLE[..SAMPLE.len().min(max)].to_string();
    }
    let mut out = String::new();
    for sp in spans {
        // SAMPLE is ASCII, so bytes are columns.
        let end = sp.end.min(max);
        if sp.start >= end {
            break;
        }
        let mut style = ContentStyle {
            foreground_color: sp.fg,
            background_color: sp.bg,
            ..Default::default()
        };
        for (on, a) in [
            (sp.bold, Attribute::Bold),
            (sp.italic, Attribute::Italic),
            (sp.underline, Attribute::Underlined),
        ] {
            if on {
                style.attributes.set(a);
            }
        }
        out.push_str(&StyledContent::new(style, &SAMPLE[sp.start..end]).to_string());
    }
    out
}

/// Human-readable list of syntaxes, user additions, and loading problems.
pub fn describe_syntaxes() -> String {
    let a = assets();
    let mut out = String::new();
    let mut all: Vec<&SyntaxReference> = a.syntaxes.syntaxes().iter().collect();
    all.sort_by_key(|s| s.name.to_lowercase());
    for s in all {
        let user = a.user_syntaxes.iter().find(|(n, _)| *n == s.name);
        let mark = if user.is_some() { "*" } else { " " };
        out.push_str(&format!(
            "{mark} {:<28} {}\n",
            s.name,
            s.file_extensions.join(", ")
        ));
    }
    match config_dir() {
        Some(d) => out.push_str(&format!(
            "\n* = loaded from {} ({} syntaxes, {} with their own theme)\n",
            d.join("syntaxes").display(),
            a.user_syntaxes.len(),
            a.syntax_themes.len()
        )),
        None => out.push_str("\n(no config directory: set HOME or LYST_CONFIG_DIR)\n"),
    }
    for e in user_themes().errors.iter().chain(&a.errors) {
        out.push_str(&format!("warning: {e}\n"));
    }
    out
}

#[derive(Clone)]
pub struct HlConfig {
    pub enabled: bool,
    theme: &'static Theme,
    /// Chosen with --theme, so it overrides themes that syntaxes ask for.
    theme_name: Option<String>,
    force: Option<&'static SyntaxReference>,
    truecolor: bool,
}

impl HlConfig {
    /// The theme chosen with --theme, if one was.
    pub fn theme_name(&self) -> Option<&str> {
        self.theme_name.as_deref()
    }

    /// The name of the theme in use when a syntax doesn't bring its own.
    pub fn current_theme(&self) -> &str {
        self.theme_name.as_deref().unwrap_or(DEFAULT_THEME)
    }

    /// Whether 24-bit colors are shown as they are (else the nearest of 256).
    pub fn truecolor(&self) -> bool {
        self.truecolor
    }

    /// These settings with highlighting on, in the theme called `name`, as if
    /// it had been chosen with --theme.
    pub fn with_theme(&self, name: &str) -> Result<Self, String> {
        let theme = find_theme(name)
            .ok_or_else(|| format!("unknown theme '{name}' (see --list-themes)"))?;
        Ok(HlConfig {
            enabled: true,
            theme,
            theme_name: Some(name.to_string()),
            ..self.clone()
        })
    }

    pub fn new(enabled: bool, theme: Option<&str>, syntax: Option<&str>) -> Result<Self, String> {
        let name = theme.unwrap_or(DEFAULT_THEME);
        let Some(theme_ref) = find_theme(name) else {
            return Err(format!("unknown theme '{name}' (see --list-themes)"));
        };
        let force = match syntax {
            Some(s) => Some(
                syntaxes()
                    .find_syntax_by_token(s)
                    .or_else(|| {
                        syntaxes()
                            .syntaxes()
                            .iter()
                            .find(|x| x.name.eq_ignore_ascii_case(s))
                    })
                    .ok_or_else(|| format!("unknown syntax '{s}' (see --list-syntaxes)"))?,
            ),
            None => None,
        };
        let truecolor = truecolor_terminal();
        Ok(HlConfig {
            enabled,
            theme: theme_ref,
            theme_name: theme.map(String::from),
            force,
            truecolor,
        })
    }
}

/// A styled byte range within one line.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    /// `None` means the terminal's default color.
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// Finds the span covering `byte`, if any. `spans` must be sorted.
pub fn span_at(spans: &[Span], byte: usize) -> Option<&Span> {
    let i = spans.partition_point(|s| s.end <= byte);
    spans.get(i).filter(|s| s.start <= byte)
}

type State = (ParseState, HighlightState);

/// Per-document highlighting state: parser checkpoints and cached spans.
pub struct DocHighlighter {
    /// The set `syntax` belongs to; parsing needs it to resolve contexts.
    set: &'static SyntaxSet,
    syntax: &'static SyntaxReference,
    theme: &'static Theme,
    /// The theme the syntax asks for, if it brings one; --theme overrides it.
    own_theme: Option<&'static Theme>,
    truecolor: bool,
    /// Parser state at the start of each chunk of `STRIDE` lines.
    checkpoints: HashMap<usize, State>,
    chunks: HashMap<usize, Vec<Vec<Span>>>,
}

impl DocHighlighter {
    /// Picks a syntax from the file name, then the first line (shebangs etc.).
    pub fn detect(doc: &Document, cfg: &HlConfig) -> Option<Self> {
        Self::detect_in(doc, cfg, assets())
    }

    fn detect_in(doc: &Document, cfg: &HlConfig, assets: &'static Assets) -> Option<Self> {
        let ss = &assets.syntaxes;
        let by_name = || {
            let mut name = Path::new(&doc.name).file_name()?.to_str()?;
            // A preprocessor may have decompressed `foo.rs.gz`: look at `foo.rs`.
            if doc.filter.is_some() {
                for ext in [".gz", ".bz2", ".xz", ".zst", ".lz", ".lzma", ".Z"] {
                    name = name.strip_suffix(ext).unwrap_or(name);
                }
            }
            let ext = Path::new(name).extension().and_then(|e| e.to_str());
            ss.find_syntax_by_extension(name)
                .or_else(|| ss.find_syntax_by_extension(ext?))
        };
        let by_first_line =
            || ss.find_syntax_by_first_line(std::str::from_utf8(&doc.line(0).1).ok()?);
        // Laid out by lyst, so known to be JSON or XML, named so or not (standard input).
        let reformatted = || {
            ss.find_syntax_by_extension(
                &doc.reformatted.as_ref()?.kind.label().to_ascii_lowercase(),
            )
        };
        let syntax = cfg
            .force
            .or_else(by_name)
            .or_else(reformatted)
            .or_else(by_first_line)?;
        if syntax.name == "Plain Text" {
            return None;
        }
        let mut h = DocHighlighter {
            set: ss,
            syntax,
            theme: cfg.theme,
            // Like Sublime, a syntax can bring its own color scheme.
            own_theme: assets.syntax_themes.get(&syntax.name).copied(),
            truecolor: cfg.truecolor,
            checkpoints: HashMap::new(),
            chunks: HashMap::new(),
        };
        h.retheme(cfg);
        Some(h)
    }

    /// Switches to `cfg`'s theme (or the syntax's own, unless one was chosen).
    pub fn retheme(&mut self, cfg: &HlConfig) {
        self.theme = match self.own_theme {
            Some(t) if cfg.theme_name.is_none() => t,
            _ => cfg.theme,
        };
        self.truecolor = cfg.truecolor;
        self.reset();
    }

    pub fn name(&self) -> &str {
        &self.syntax.name
    }

    /// Forgets cached results (e.g. after the file grew).
    pub fn reset(&mut self) {
        self.chunks.clear();
        self.checkpoints.clear();
        self.checkpoints.insert(0, self.fresh());
    }

    fn fresh(&self) -> State {
        let hl = Highlighter::new(self.theme);
        (
            ParseState::new(self.syntax),
            HighlightState::new(&hl, ScopeStack::new()),
        )
    }

    pub fn spans(&mut self, doc: &Document, line: usize) -> Vec<Span> {
        let chunk = line / STRIDE;
        if !self.chunks.contains_key(&chunk) {
            self.compute(doc, chunk);
        }
        self.chunks
            .get(&chunk)
            .and_then(|c| c.get(line % STRIDE))
            .cloned()
            .unwrap_or_default()
    }

    fn compute(&mut self, doc: &Document, chunk: usize) {
        if self.chunks.len() >= MAX_CACHED_CHUNKS {
            self.chunks.clear();
        }
        if self.checkpoints.len() >= MAX_CHECKPOINTS {
            // Keep the start of the file and the half nearest this chunk.
            let near = MAX_CHECKPOINTS / 4;
            self.checkpoints
                .retain(|&c, _| c == 0 || c.abs_diff(chunk) <= near);
        }
        let start = (chunk.saturating_sub(MAX_CATCHUP)..=chunk)
            .rev()
            .find(|c| self.checkpoints.contains_key(c));
        let (mut c, (mut ps, mut hs)) = match start {
            Some(c) => (c, self.checkpoints[&c].clone()),
            None => (chunk, self.fresh()),
        };
        let hl = Highlighter::new(self.theme);
        while c <= chunk {
            let lines = c * STRIDE..((c + 1) * STRIDE).min(doc.line_count());
            let spans: Vec<Vec<Span>> = lines
                .map(|l| self.line(&mut ps, &mut hs, &hl, &doc.line(l).1))
                .collect();
            self.chunks.insert(c, spans);
            self.checkpoints.insert(c + 1, (ps.clone(), hs.clone()));
            c += 1;
        }
    }

    fn line(
        &self,
        ps: &mut ParseState,
        hs: &mut HighlightState,
        hl: &Highlighter,
        bytes: &[u8],
    ) -> Vec<Span> {
        if bytes.len() > MAX_LINE {
            return Vec::new();
        }
        let (text, valid) = match std::str::from_utf8(bytes) {
            Ok(s) => (format!("{s}\n"), true),
            Err(_) => (format!("{}\n", String::from_utf8_lossy(bytes)), false),
        };
        let Ok(ops) = ps.parse_line(&text, self.set) else {
            return Vec::new();
        };
        // Text the theme doesn't single out keeps the terminal's own colors, so
        // dark-background themes stay readable on light terminals. (These are
        // syntect's fallbacks when a theme sets no defaults.)
        let default_fg = self
            .theme
            .settings
            .foreground
            .unwrap_or(syntect::highlighting::Color::BLACK);
        let default_bg = self
            .theme
            .settings
            .background
            .unwrap_or(syntect::highlighting::Color::WHITE);
        let mut spans = Vec::new();
        let mut pos = 0;
        for (style, piece) in HighlightIterator::new(hs, &ops, &text, hl) {
            // Lossy-decoded lines have shifted offsets: advance state, show plain.
            if valid {
                let end = (pos + piece.len()).min(bytes.len());
                if end > pos {
                    spans.push(Span {
                        start: pos,
                        end,
                        fg: (style.foreground != default_fg)
                            .then(|| self.color(style.foreground))
                            .flatten(),
                        bg: (style.background != default_bg)
                            .then(|| self.color(style.background))
                            .flatten(),
                        bold: style.font_style.contains(FontStyle::BOLD),
                        italic: style.font_style.contains(FontStyle::ITALIC),
                        underline: style.font_style.contains(FontStyle::UNDERLINE),
                    });
                }
            }
            pos += piece.len();
        }
        spans
    }

    /// bat's convention: alpha 0 encodes an ANSI palette index in the red
    /// channel, alpha 1 means "terminal default"; anything else is RGB.
    fn color(&self, c: syntect::highlighting::Color) -> Option<Color> {
        match c.a {
            0 => Some(Color::AnsiValue(c.r)),
            1 => None,
            _ if self.truecolor => Some(Color::Rgb {
                r: c.r,
                g: c.g,
                b: c.b,
            }),
            _ => Some(Color::AnsiValue(rgb_to_256(c.r, c.g, c.b))),
        }
    }
}

/// Nearest xterm-256 palette entry.
fn rgb_to_256(r: u8, g: u8, b: u8) -> u8 {
    if r == g && g == b {
        return match r {
            0..8 => 16,
            249.. => 231,
            _ => 232 + ((r as u16 - 8) * 24 / 241) as u8,
        };
    }
    let q = |v: u8| {
        if v < 48 {
            0
        } else if v < 115 {
            1
        } else {
            (v - 35) / 40
        }
    };
    16 + 36 * q(r) + 6 * q(g) + q(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> HlConfig {
        HlConfig::new(true, None, None).unwrap()
    }

    #[test]
    fn theme_list_shows_samples_only_in_color() {
        let plain = list_themes(false, 200);
        assert!(plain.lines().any(|l| l == "ansi"), "{plain}");
        assert!(!plain.contains('\x1b') && !plain.contains("fn hi"));
        let colored = list_themes(true, 200);
        let strip = |l: &str| {
            regex::Regex::new("\x1b\\[[0-9;]*m")
                .unwrap()
                .replace_all(l, "")
                .into_owned()
        };
        let line = colored
            .lines()
            .find(|l| l.starts_with("Monokai Extended "))
            .unwrap();
        assert!(line.contains('\x1b'), "{line:?}");
        assert!(strip(line).ends_with(SAMPLE), "{line:?}");
        assert_eq!(colored.lines().count(), plain.lines().count());
        // Cut to the width; too narrow for a sample, just names.
        let names = all_themes().iter().map(|(n, ..)| n.len()).max().unwrap();
        let cut = list_themes(true, names + 2 + 12);
        // (User themes from the config directory end in their path instead.)
        let samples = cut.lines().filter(|l| l.contains('\x1b'));
        assert!(
            samples.map(strip).all(|l| l.len() <= names + 2 + 12),
            "{cut}"
        );
        assert_eq!(list_themes(true, names + 5), plain);
    }

    #[test]
    fn detects_by_extension_name_and_shebang() {
        let d = Document::from_bytes("x/main.rs", b"fn main() {}\n".to_vec());
        assert_eq!(DocHighlighter::detect(&d, &cfg()).unwrap().name(), "Rust");
        let d = Document::from_bytes("Makefile", b"all:\n".to_vec());
        assert_eq!(
            DocHighlighter::detect(&d, &cfg()).unwrap().name(),
            "Makefile"
        );
        let d = Document::from_bytes("script", b"#!/usr/bin/env python3\nprint(1)\n".to_vec());
        assert_eq!(DocHighlighter::detect(&d, &cfg()).unwrap().name(), "Python");
        let d = Document::from_bytes("lib.py.gz", b"x = 1\n".to_vec())
            .filtered(Some("lesspipe".into()));
        assert_eq!(DocHighlighter::detect(&d, &cfg()).unwrap().name(), "Python");
        let d = Document::from_bytes("notes", b"hello\n".to_vec());
        assert!(DocHighlighter::detect(&d, &cfg()).is_none());
    }

    #[test]
    fn checkpoints_far_away_are_dropped_past_the_cap() {
        let src = "/* start\nstill comment */ let x = 1;\n".repeat(3 * STRIDE);
        let d = Document::from_bytes("a.rs", src.into_bytes());
        let mut h = DocHighlighter::detect(&d, &cfg()).unwrap();
        // As if a huge file had been read from end to end.
        for c in 1..MAX_CHECKPOINTS {
            h.checkpoints.insert(c + 1000, h.fresh());
        }
        assert_eq!(h.checkpoints.len(), MAX_CHECKPOINTS);
        let before = h.spans(&d, 2 * STRIDE + 1);
        assert!(
            h.checkpoints.len() < MAX_CHECKPOINTS / 2 + 10,
            "{} kept",
            h.checkpoints.len()
        );
        assert!(h.checkpoints.contains_key(&0) && h.checkpoints.contains_key(&1001));
        assert!(!h.checkpoints.contains_key(&(MAX_CHECKPOINTS + 999)));
        // Highlighting is unchanged: the near checkpoints are the real ones.
        let mut fresh = DocHighlighter::detect(&d, &cfg()).unwrap();
        let key = |v: Vec<Span>| {
            v.iter()
                .map(|s| (s.start, s.end, s.fg, s.bg, s.bold))
                .collect::<Vec<_>>()
        };
        assert_eq!(key(before), key(fresh.spans(&d, 2 * STRIDE + 1)));
    }

    #[test]
    fn spans_cover_line_and_state_carries_across_lines() {
        let src = "/* start\nstill comment */ let x = 1;\n";
        let d = Document::from_bytes("a.rs", src.as_bytes().to_vec());
        let mut h = DocHighlighter::detect(&d, &cfg()).unwrap();
        let spans = h.spans(&d, 1);
        assert_eq!(spans.first().unwrap().start, 0);
        assert_eq!(spans.last().unwrap().end, d.line(1).1.len());
        // "still" is inside the block comment, "let" is a keyword: different styles.
        let comment = span_at(&spans, 0).unwrap().fg;
        let keyword = span_at(&spans, 17).unwrap().fg;
        assert_ne!(comment, keyword);
    }

    #[test]
    fn bad_names_are_reported() {
        assert!(HlConfig::new(true, Some("nope"), None).is_err());
        assert!(HlConfig::new(true, None, Some("nope")).is_err());
        assert!(HlConfig::new(true, Some("ansi"), Some("rust")).is_ok());
    }

    #[test]
    fn user_syntax_with_its_own_theme() {
        let dir = std::env::temp_dir().join(format!("lyst-cfg-{}", std::process::id()));
        let syn = dir.join("syntaxes").join("bio");
        std::fs::create_dir_all(&syn).unwrap();
        std::fs::write(
            syn.join("dna.sublime-syntax"),
            "%YAML 1.2\n---\nname: dna\nfile_extensions: [.dna]\nscope: text.dna\ncontexts:\n  main:\n    - match: '^>.*'\n      scope: header\n    - match: '[Aa]++'\n      scope: ntA\n",
        )
        .unwrap();
        std::fs::write(
            syn.join("dna.sublime-settings"),
            "// comment\n{\n    // \"color_scheme\": \"wrong.tmTheme\",\n    \"color_scheme\": \"Packages/bio/biotheme.tmTheme\",\n}\n",
        )
        .unwrap();
        std::fs::write(
            syn.join("biotheme.tmTheme"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>name</key><string>bio</string><key>settings</key><array>
<dict><key>settings</key><dict><key>foreground</key><string>#F8F8F2</string><key>background</key><string>#272822</string></dict></dict>
<dict><key>scope</key><string>ntA</string><key>settings</key><dict><key>foreground</key><string>#000000</string><key>background</key><string>#47FF19</string></dict></dict>
</array></dict></plist>"#,
        )
        .unwrap();

        let themes: &'static UserThemes = Box::leak(Box::new(UserThemes::load(Some(&dir))));
        let assets: &'static Assets = Box::leak(Box::new(Assets::load(Some(&dir), themes)));
        assert!(assets.errors.is_empty(), "{:?}", assets.errors);
        assert!(assets.syntax_themes.contains_key("dna"));

        let doc = Document::from_bytes("x.dna", b">seq1\nCAAAG\n".to_vec());
        let mut h = DocHighlighter::detect_in(&doc, &cfg(), assets).unwrap();
        assert_eq!(h.name(), "dna");
        let spans = h.spans(&doc, 1);
        let a = span_at(&spans, 1).unwrap();
        assert!(a.bg.is_some(), "nucleotide gets the theme's background");
        // Unscoped text ("C") keeps the terminal defaults, not the theme's dark base.
        let c = span_at(&spans, 0).unwrap();
        assert_eq!((c.fg, c.bg), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
