//! The settings file, `config` in the configuration directory: command-line
//! options, one per line, read before the command line (which wins). Like
//! LIST's Alt-C "cloning", Ctrl-S or Alt-C saves the current settings to
//! it, keeping any other lines.
//!
//! ```text
//! # comments and blank lines are ignored
//! --classic
//! --tabs=4
//! --theme Solarized (dark)
//! ```
//!
//! A line holds one option, with its value after `=` or a space; the rest
//! of the line is the value, so it may contain spaces.

use crate::browser::Sort;
use crate::encoding::Encoding;
use crate::scope::SoundView;
use std::io;
use std::path::{Path, PathBuf};

/// The settings file's name in the configuration directory.
pub const FILE: &str = "config";

/// Where the settings file is (or would be).
pub fn path() -> Option<PathBuf> {
    crate::highlight::config_dir().map(|d| d.join(FILE))
}

/// A path for messages, with `~` for the home directory.
pub fn shown(path: &Path) -> String {
    match crate::paths::home().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The command-line arguments in a settings file's text.
pub fn parse(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        match l.split_once(char::is_whitespace) {
            Some((opt, value)) if l.starts_with('-') && !opt.contains('=') => {
                args.push(opt.to_string());
                args.push(value.trim().to_string());
            }
            _ => args.push(l.to_string()),
        }
    }
    args
}

/// Reads the settings file's arguments: none if there's no file.
pub fn read(path: &Path) -> io::Result<Vec<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(parse(&text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// The settings a save records: what can be changed while lyst runs, and
/// how it looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub wrap: bool,
    pub numbers: bool,
    pub tabs: usize,
    pub encoding: Encoding,
    pub regex: bool,
    pub highlight: bool,
    /// Set with --theme; None is the default.
    pub theme: Option<String>,
    pub ansi: bool,
    pub mouse: bool,
    pub classic: bool,
    pub wide: bool,
    pub preview: bool,
    pub sort: Sort,
    pub reverse_sort: bool,
    pub hidden: bool,
    pub sound_view: SoundView,
    /// Set with --octave-bands; None is as many as fit.
    pub octave_bands: Option<u8>,
}

impl Default for Settings {
    /// lyst's settings with no options given.
    fn default() -> Self {
        Settings {
            wrap: false,
            numbers: false,
            tabs: 8,
            encoding: Encoding::Utf8,
            regex: false,
            highlight: true,
            theme: None,
            ansi: true,
            mouse: true,
            classic: false,
            wide: false,
            preview: false,
            sort: Sort::Name,
            reverse_sort: false,
            hidden: false,
            sound_view: SoundView::Waveform,
            octave_bands: None,
        }
    }
}

/// Options a save manages, and their short forms: lines setting any of
/// them are replaced by the saved settings.
const MANAGED: &[&str] = &[
    "--wrap",
    "-w",
    "--no-wrap",
    "--numbers",
    "-n",
    "--no-numbers",
    "--tabs",
    "-t",
    "--encoding",
    "-e",
    "--regex",
    "-r",
    "--no-regex",
    "--no-syntax",
    "--highlight",
    "--theme",
    "--no-ansi",
    "--ansi",
    "--no-mouse",
    "--mouse",
    "--classic",
    "--no-classic",
    "--wide",
    "--no-wide",
    "--preview",
    "--no-preview",
    "--sort",
    "--reverse-sort",
    "--no-reverse-sort",
    "--hidden",
    "--no-hidden",
    "--sound-view",
    "--octave-bands",
];

const HEADER: &str = "\
# lyst settings: command-line options, one per line (see lyst --help).
# Options given on the command line win; each on/off option has an
# opposite (--no-wrap, --mouse, ...) for that. Ctrl-S or Alt-C in lyst
# saves the current settings here, keeping any other lines.
";

impl Settings {
    /// The options that give these settings, leaving out the defaults.
    pub fn options(&self) -> Vec<String> {
        let d = Settings::default();
        let mut v: Vec<String> = Vec::new();
        let mut flag = |on: bool, default: bool, yes: &str, no: &str| {
            if on != default {
                v.push(if on { yes } else { no }.to_string());
            }
        };
        flag(self.wrap, d.wrap, "--wrap", "--no-wrap");
        flag(self.numbers, d.numbers, "--numbers", "--no-numbers");
        flag(self.regex, d.regex, "--regex", "--no-regex");
        flag(self.highlight, d.highlight, "--highlight", "--no-syntax");
        flag(self.ansi, d.ansi, "--ansi", "--no-ansi");
        flag(self.mouse, d.mouse, "--mouse", "--no-mouse");
        flag(self.classic, d.classic, "--classic", "--no-classic");
        flag(self.wide, d.wide, "--wide", "--no-wide");
        flag(self.preview, d.preview, "--preview", "--no-preview");
        flag(
            self.reverse_sort,
            d.reverse_sort,
            "--reverse-sort",
            "--no-reverse-sort",
        );
        flag(self.hidden, d.hidden, "--hidden", "--no-hidden");
        if self.tabs != d.tabs {
            v.push(format!("--tabs={}", self.tabs));
        }
        if self.encoding != d.encoding {
            v.push(format!("--encoding={}", value_name(self.encoding)));
        }
        if self.sort != d.sort {
            v.push(format!("--sort={}", value_name(self.sort)));
        }
        if self.sound_view != d.sound_view {
            v.push(format!("--sound-view={}", value_name(self.sound_view)));
        }
        if let Some(n) = self.octave_bands {
            v.push(format!("--octave-bands={n}"));
        }
        if let Some(t) = &self.theme {
            v.push(format!("--theme={t}"));
        }
        v
    }

    /// The settings file's new text: `old` with the options a save
    /// manages replaced by these settings, where the first of them was.
    pub fn render(&self, old: &str) -> String {
        let mut out = String::new();
        if old.trim().is_empty() {
            out.push_str(HEADER);
        }
        let mut placed = false;
        let mut place = |out: &mut String| {
            if !placed {
                for o in self.options() {
                    out.push_str(&o);
                    out.push('\n');
                }
                placed = true;
            }
        };
        for line in old.lines() {
            if MANAGED.contains(&option_name(line)) {
                place(&mut out);
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        place(&mut out);
        out
    }

    /// Writes these settings to the file at `path`, keeping its other
    /// lines, and creating it (and its directory) if needed.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let old = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Written beside it and renamed over it, so a failed write can't
        // leave half a file.
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.render(&old))?;
        std::fs::rename(&tmp, path)
    }
}

/// The option a settings line sets: `--tabs` in `--tabs=4` or `--tabs 4`,
/// `-t` in `-t4`. Empty for comments and blank lines.
fn option_name(line: &str) -> &str {
    let l = line.trim();
    if l.starts_with("--") {
        l.split(|c: char| c == '=' || c.is_whitespace())
            .next()
            .unwrap_or(l)
    } else if l.starts_with('-') && l.len() >= 2 && l.is_char_boundary(2) {
        &l[..2]
    } else {
        ""
    }
}

/// How a value is written on the command line: `cp437`, `ext`.
fn value_name(v: impl clap::ValueEnum) -> String {
    v.to_possible_value()
        .map(|p| p.get_name().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_lines_into_arguments() {
        let text = "# a comment\n\n  --classic  \n--tabs=4\n--theme Solarized (dark)\n-t 2\n-w\n";
        assert_eq!(
            parse(text),
            [
                "--classic",
                "--tabs=4",
                "--theme",
                "Solarized (dark)",
                "-t",
                "2",
                "-w"
            ]
        );
    }

    #[test]
    fn options_leave_out_defaults() {
        assert!(Settings::default().options().is_empty());
        let s = Settings {
            wrap: true,
            mouse: false,
            highlight: false,
            tabs: 4,
            encoding: Encoding::Cp437,
            sort: Sort::Ext,
            reverse_sort: true,
            theme: Some("Solarized (dark)".into()),
            ..Settings::default()
        };
        assert_eq!(
            s.options(),
            [
                "--wrap",
                "--no-syntax",
                "--no-mouse",
                "--reverse-sort",
                "--tabs=4",
                "--encoding=cp437",
                "--sort=ext",
                "--theme=Solarized (dark)"
            ]
        );
    }

    #[test]
    fn rendering_keeps_other_lines_and_replaces_managed_ones_in_place() {
        let s = Settings {
            classic: true,
            tabs: 4,
            ..Settings::default()
        };
        let new = s.render("");
        assert!(
            new.starts_with("# lyst settings"),
            "a new file explains itself"
        );
        assert!(new.ends_with("--classic\n--tabs=4\n"));

        let old = "# mine\n--no-preprocess\n--wrap\n# tabs:\n-t2\n--hex\n";
        assert_eq!(
            s.render(old),
            "# mine\n--no-preprocess\n--classic\n--tabs=4\n# tabs:\n--hex\n"
        );
        // Saving the defaults clears the managed lines and keeps the rest.
        assert_eq!(
            Settings::default().render(old),
            "# mine\n--no-preprocess\n# tabs:\n--hex\n"
        );
    }

    #[test]
    fn option_names() {
        assert_eq!(option_name("--tabs=4"), "--tabs");
        assert_eq!(option_name(" --theme Monokai Extended"), "--theme");
        assert_eq!(option_name("-t4"), "-t");
        assert_eq!(option_name("# --wrap"), "");
        assert_eq!(option_name(""), "");
    }

    #[test]
    fn saving_creates_the_directory_and_replaces_the_file() {
        let dir = std::env::temp_dir().join(format!("lyst-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested").join(FILE);
        Settings {
            wrap: true,
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        assert_eq!(read(&path).unwrap(), ["--wrap"]);
        Settings {
            numbers: true,
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        assert_eq!(read(&path).unwrap(), ["--numbers"]);
        assert!(!path.with_extension("tmp").exists());
        assert!(read(&dir.join("missing")).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
