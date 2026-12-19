//! File names colored by type, as `ls` colors them: from `LS_COLORS` (GNU
//! ls, set by `dircolors`), else BSD and macOS ls's `LSCOLORS`, else ls's
//! own defaults (GNU's, or BSD's on macOS and the BSDs). The `lscolors`
//! crate does the matching; BSD's format is translated into GNU's for it.

use crate::app::Style;
use crossterm::style::Color;
use lscolors::LsColors;
use std::path::Path;

/// BSD ls's colors when `LSCOLORS` isn't set.
const BSD_DEFAULT: &str = "exfxcxdxbxegedabagacad";

/// The kinds of file `LSCOLORS` colors, in its order, by their GNU names.
const BSD_KINDS: [&str; 11] = [
    "di", "ln", "so", "pi", "ex", "bd", "cd", "su", "sg", "tw", "ow",
];

pub struct FileColors(LsColors);

impl FileColors {
    pub fn from_env() -> Self {
        let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        Self::from_vars(var("LS_COLORS").as_deref(), var("LSCOLORS").as_deref())
    }

    fn from_vars(gnu: Option<&str>, bsd: Option<&str>) -> Self {
        let bsd_ls = cfg!(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ));
        FileColors(match (gnu, bsd) {
            (Some(g), _) => LsColors::from_string(g),
            (None, Some(b)) => LsColors::from_string(&bsd_to_gnu(b)),
            (None, None) if bsd_ls => LsColors::from_string(&bsd_to_gnu(BSD_DEFAULT)),
            (None, None) => LsColors::default(),
        })
    }

    /// The style for a directory entry, over `base`, or None if ls leaves
    /// it uncolored.
    pub fn entry(&self, e: &std::fs::DirEntry, base: Style) -> Option<Style> {
        self.0.style_for(e).map(|s| convert(s, base))
    }

    /// The style for the file at `path` (not following a symlink).
    pub fn path(&self, path: &Path, base: Style) -> Option<Style> {
        self.0.style_for_path(path).map(|s| convert(s, base))
    }

    /// The style for directories in general, for `..`.
    pub fn dir(&self, base: Style) -> Option<Style> {
        self.0
            .style_for_indicator(lscolors::Indicator::Directory)
            .map(|s| convert(s, base))
    }
}

/// BSD's `LSCOLORS` as `LS_COLORS`: a foreground and background letter for
/// each kind of file. a–h are black, red, green, brown, blue, magenta,
/// cyan and light grey; capitals are bold (or bright, as a background);
/// x is the default.
fn bsd_to_gnu(bsd: &str) -> String {
    let full: Vec<u8> = bsd
        .bytes()
        .chain(BSD_DEFAULT.bytes().skip(bsd.len()))
        .collect();
    let mut out = String::new();
    for (i, kind) in BSD_KINDS.iter().enumerate() {
        let (fg, bg) = (full[2 * i], full[2 * i + 1]);
        let mut codes = Vec::new();
        match fg {
            b'a'..=b'h' => codes.push((30 + fg - b'a').to_string()),
            b'A'..=b'H' => codes.extend(["1".to_string(), (30 + fg - b'A').to_string()]),
            _ => {}
        }
        match bg {
            b'a'..=b'h' => codes.push((40 + bg - b'a').to_string()),
            b'A'..=b'H' => codes.push((100 + bg - b'A').to_string()),
            _ => {}
        }
        if codes.is_empty() {
            codes.push("0".into());
        }
        out += &format!("{kind}={}:", codes.join(";"));
    }
    // BSD ls doesn't color sticky directories that others can't write to.
    out += "st=0:";
    out
}

fn convert(s: &lscolors::Style, base: Style) -> Style {
    let f = &s.font_style;
    Style {
        fg: s.foreground.map_or(base.fg, color),
        bg: s.background.map_or(base.bg, color),
        bold: f.bold,
        dim: f.dimmed,
        italic: f.italic,
        underline: f.underline,
        reverse: f.reverse,
    }
}

fn color(c: lscolors::Color) -> Color {
    use lscolors::Color as L;
    match c {
        L::Black => Color::Black,
        L::Red => Color::DarkRed,
        L::Green => Color::DarkGreen,
        L::Yellow => Color::DarkYellow,
        L::Blue => Color::DarkBlue,
        L::Magenta => Color::DarkMagenta,
        L::Cyan => Color::DarkCyan,
        L::White => Color::Grey,
        L::BrightBlack => Color::DarkGrey,
        L::BrightRed => Color::Red,
        L::BrightGreen => Color::Green,
        L::BrightYellow => Color::Yellow,
        L::BrightBlue => Color::Blue,
        L::BrightMagenta => Color::Magenta,
        L::BrightCyan => Color::Cyan,
        L::BrightWhite => Color::White,
        L::Fixed(n) => Color::AnsiValue(n),
        L::RGB(r, g, b) => Color::Rgb { r, g, b },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::st;

    const BASE: Style = st(Color::Reset, Color::Reset);

    #[test]
    fn bsd_colors_translate_to_gnu() {
        assert_eq!(
            bsd_to_gnu("Gxfxcxdxbxegedabagacad"),
            "di=1;36:ln=35:so=32:pi=33:ex=31:bd=34;46:cd=34;43:su=30;41:sg=30;46:tw=30;42:ow=30;43:st=0:"
        );
        // Short strings take the rest from BSD's defaults; x is no color.
        assert!(bsd_to_gnu("xx").starts_with("di=0:ln=35:"));
        assert!(bsd_to_gnu("aH").starts_with("di=30;107:"));
    }

    #[test]
    fn styles_come_from_the_variables() {
        let dir = std::env::temp_dir().join(format!("lyst-colors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.tar"), "").unwrap();
        std::fs::write(dir.join("plain"), "").unwrap();

        let gnu = FileColors::from_vars(Some("di=01;34:*.tar=31"), None);
        let d = gnu.path(&dir.join("sub"), BASE).unwrap();
        assert_eq!((d.fg, d.bold), (Color::DarkBlue, true));
        assert_eq!(
            gnu.path(&dir.join("a.tar"), BASE).unwrap().fg,
            Color::DarkRed
        );
        assert!(
            gnu.path(&dir.join("plain"), BASE).is_none(),
            "plain files keep the base style"
        );

        // LS_COLORS wins over LSCOLORS, as in GNU ls.
        let both = FileColors::from_vars(Some("di=32"), Some("Gxfxcxdxbxegedabagacad"));
        assert_eq!(both.dir(BASE).unwrap().fg, Color::DarkGreen);
        let bsd = FileColors::from_vars(None, Some("Gxfxcxdxbxegedabagacad"));
        let d = bsd.dir(BASE).unwrap();
        assert_eq!((d.fg, d.bold), (Color::DarkCyan, true));
        assert!(
            bsd.path(&dir.join("a.tar"), BASE).is_none(),
            "BSD ls doesn't color by extension"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let exe = dir.join("run");
            std::fs::write(&exe, "").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("plain", dir.join("link")).unwrap();
            assert_eq!(bsd.path(&exe, BASE).unwrap().fg, Color::DarkRed);
            assert_eq!(
                bsd.path(&dir.join("link"), BASE).unwrap().fg,
                Color::DarkMagenta
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn colors_keep_the_base_where_unset() {
        let base = st(Color::Grey, Color::DarkBlue);
        let s = FileColors::from_vars(Some("di=1"), None).dir(base).unwrap();
        assert_eq!((s.fg, s.bg, s.bold), (Color::Grey, Color::DarkBlue, true));
    }
}
