mod app;
mod archive;
mod bgzf;
mod browser;
mod comic;
mod compress;
mod data;
mod doc;
mod encoding;
mod external;
mod filecolors;
mod findfiles;
mod goto;
mod highlight;
mod history;
mod job;
#[cfg(unix)]
mod owners;
mod paths;
mod picture;
mod preprocess;
mod preview;
mod reformat;
mod rows;
mod rtf;
mod scope;
mod search;
mod settings;
mod sound;
mod table;
mod themepick;
mod ui;
mod usage;
mod waveform;

use app::{App, Options, Source};
use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::{cursor, execute, terminal};
use encoding::Encoding;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use ui::Ui;

/// A fast, keyboard-driven file viewer in the spirit of Vernon Buerg's LIST.
#[derive(Parser)]
#[command(
    version,
    disable_version_flag = true,
    args_override_self = true,
    after_help = "With no files (or a directory), opens a file browser. Press F1 or ? in the viewer for keys.\n\
Use - for standard input.\n\n\
Settings: options are also read from a settings file, one per line, before the command line:\n\
`config` in $LYST_CONFIG_DIR, else $XDG_CONFIG_HOME/lyst, else ~/.config/lyst. Ctrl-S or Alt-C\n\
in lyst saves the current settings there. Each on/off option has an opposite to override it:\n\
--no-wrap, --no-numbers, --no-hex, --no-regex, --highlight, --ansi, --mouse, --no-classic,\n\
--no-wide, --no-preview, --preview-preprocess, --no-reverse-sort, --no-hidden, --preprocess, --ls-colors."
)]
struct Cli {
    /// Files to view, or a directory to browse (default: browse the current directory)
    files: Vec<PathBuf>,
    /// Wrap long lines
    #[arg(short, long, overrides_with = "no_wrap")]
    wrap: bool,
    #[arg(long, hide = true, overrides_with = "wrap")]
    no_wrap: bool,
    /// Start in hex dump mode
    #[arg(short = 'x', long, overrides_with = "no_hex")]
    hex: bool,
    #[arg(long, hide = true, overrides_with = "hex")]
    no_hex: bool,
    /// Show line numbers
    #[arg(short, long, overrides_with = "no_numbers")]
    numbers: bool,
    #[arg(long, hide = true, overrides_with = "numbers")]
    no_numbers: bool,
    /// Tab width
    #[arg(short, long, default_value_t = 8, value_parser = clap::value_parser!(u8).range(1..=32))]
    tabs: u8,
    /// Character encoding
    #[arg(short, long, value_enum, default_value_t = Encoding::Utf8)]
    encoding: Encoding,
    /// Follow the file as it grows, like tail -f
    #[arg(short, long)]
    follow: bool,
    /// Treat search patterns as regular expressions
    #[arg(short, long, overrides_with = "no_regex")]
    regex: bool,
    #[arg(long, hide = true, overrides_with = "regex")]
    no_regex: bool,
    /// Search for PATTERN on startup
    #[arg(short = 'p', long, value_name = "PATTERN")]
    search: Option<String>,
    /// Start at line N
    #[arg(short = 'l', long, value_name = "N")]
    line: Option<usize>,
    /// Don't syntax-highlight (toggle with S in the viewer)
    #[arg(long, overrides_with = "highlight")]
    no_syntax: bool,
    #[arg(long, hide = true, overrides_with = "no_syntax")]
    highlight: bool,
    /// Highlighting theme (default `ansi`, which uses your terminal's colors)
    #[arg(long, value_name = "NAME")]
    theme: Option<String>,
    /// Force a syntax (e.g. rust, py, "Markdown") instead of detecting it
    #[arg(long, value_name = "NAME")]
    syntax: Option<String>,
    /// List available highlighting themes and exit
    #[arg(long)]
    list_themes: bool,
    /// List known syntaxes (including ones added in the config directory) and exit
    #[arg(long)]
    list_syntaxes: bool,
    /// Ignore LYST_OPEN / LESSOPEN input preprocessors
    #[arg(long, overrides_with = "preprocess")]
    no_preprocess: bool,
    #[arg(long, hide = true, overrides_with = "no_preprocess")]
    preprocess: bool,
    /// Show ANSI escape sequences raw instead of as colors (toggle with C)
    #[arg(long, overrides_with = "ansi")]
    no_ansi: bool,
    #[arg(long, hide = true, overrides_with = "no_ansi")]
    ansi: bool,
    /// Don't capture the mouse (toggle with F9)
    #[arg(long, overrides_with = "mouse")]
    no_mouse: bool,
    #[arg(long, hide = true, overrides_with = "no_mouse")]
    mouse: bool,
    /// Show only names in the file browser, in as many columns as fit (toggle with F4)
    #[arg(long, overrides_with = "no_wide")]
    wide: bool,
    #[arg(long, hide = true, overrides_with = "wide")]
    no_wide: bool,
    /// Show the selected file in a pane beside the file browser's list (toggle with P)
    #[arg(long, overrides_with = "no_preview")]
    preview: bool,
    #[arg(long, hide = true, overrides_with = "preview")]
    no_preview: bool,
    /// Don't run the input preprocessor (LESSOPEN) for the file browser's preview
    #[arg(long, overrides_with = "preview_preprocess")]
    no_preview_preprocess: bool,
    #[arg(long, hide = true, overrides_with = "no_preview_preprocess")]
    preview_preprocess: bool,
    /// Don't color the file browser's names by file type (LS_COLORS or LSCOLORS, as ls does)
    #[arg(long, overrides_with = "ls_colors")]
    no_ls_colors: bool,
    #[arg(long, hide = true, overrides_with = "no_ls_colors")]
    ls_colors: bool,
    /// Sort the file browser by name, extension, size or date (change with F2)
    #[arg(long, value_enum, value_name = "BY", default_value_t = browser::Sort::Name)]
    sort: browser::Sort,
    /// Reverse the file browser's sort; directories still come first (toggle with R)
    #[arg(long, overrides_with = "no_reverse_sort")]
    reverse_sort: bool,
    #[arg(long, hide = true, overrides_with = "reverse_sort")]
    no_reverse_sort: bool,
    /// Show dotfiles in the file browser (toggle with F3)
    #[arg(long, overrides_with = "no_hidden")]
    hidden: bool,
    #[arg(long, hide = true, overrides_with = "hidden")]
    no_hidden: bool,
    /// What to show above a sound's details while it plays (change with Tab)
    #[arg(long, value_enum, value_name = "VIEW", default_value_t = scope::SoundView::Waveform)]
    sound_view: scope::SoundView,
    /// Bands to an octave in the analyzer: 1, or 3 (the default where they fit)
    #[arg(long, value_name = "1|3", value_parser = octave_bands)]
    octave_bands: Option<u8>,
    /// DOS-style white-on-blue colors
    #[arg(long, overrides_with = "no_classic")]
    classic: bool,
    #[arg(long, hide = true, overrides_with = "classic")]
    no_classic: bool,
    /// Ignore the settings file
    #[arg(long)]
    no_config: bool,
    /// Print version
    #[arg(short = 'v', visible_short_alias = 'V', long = "version", action = clap::ArgAction::Version)]
    _version: (),
}

fn octave_bands(s: &str) -> Result<u8, String> {
    match s {
        "1" => Ok(1),
        "3" => Ok(3),
        _ => Err("it's 1 or 3".into()),
    }
}

/// The command line with the settings file's options put first, so the
/// command line's own win.
fn arguments() -> Result<Vec<std::ffi::OsString>, String> {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.iter().skip(1).any(|a| a == "--no-config") {
        return Ok(args);
    }
    let Some(path) = settings::path() else {
        return Ok(args);
    };
    let saved = settings::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if saved.is_empty() {
        return Ok(args);
    }
    // Checked on their own first, so mistakes are blamed on the file.
    let alone = std::iter::once("lyst".to_string()).chain(saved.iter().cloned());
    match Cli::try_parse_from(alone) {
        Ok(c) if !c.files.is_empty() => {
            return Err(format!(
                "{}: only options belong in the settings file, not file names",
                path.display()
            ));
        }
        Ok(_) => {}
        Err(e) => {
            let first = e
                .to_string()
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches("error: ")
                .to_string();
            return Err(format!("{}: {first}", path.display()));
        }
    }
    let rest = args.split_off(1);
    args.extend(saved.into_iter().map(Into::into));
    args.extend(rest);
    Ok(args)
}

fn main() -> ExitCode {
    let cli = match arguments() {
        Ok(args) => Cli::parse_from(args),
        Err(e) => {
            eprintln!("lyst: {e} (--no-config ignores it)");
            return ExitCode::from(2);
        }
    };
    if cli.list_themes {
        // Samples of each theme only for people reading them, not for scripts.
        use std::io::IsTerminal;
        let color =
            io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
        let width = terminal::size().map_or(80, |(w, _)| w as usize);
        print!("{}", highlight::list_themes(color, width));
        return ExitCode::SUCCESS;
    }
    if cli.list_syntaxes {
        print!("{}", highlight::describe_syntaxes());
        return ExitCode::SUCCESS;
    }
    preprocess::init(!cli.no_preprocess);
    preprocess::set_feedback(preprocess::Feedback::Stderr);
    // Loading syntax definitions takes a moment; do it while we start up.
    std::thread::spawn(highlight::preload);
    let highlight =
        match highlight::HlConfig::new(!cli.no_syntax, cli.theme.as_deref(), cli.syntax.as_deref())
        {
            Ok(h) => h,
            Err(e) => {
                eprintln!("lyst: {e}");
                return ExitCode::from(2);
            }
        };

    let mut sources: Vec<Source> = cli
        .files
        .iter()
        .map(|p| {
            if p.as_os_str() == "-" {
                Source::Stdin
            } else {
                Source::Path(p.clone())
            }
        })
        .collect();
    let browse_dir = match cli.files.as_slice() {
        [] if io::stdin().is_terminal() => Some(PathBuf::from(".")),
        [p] if p.is_dir() => Some(p.clone()),
        _ => None,
    };
    if sources.is_empty() {
        sources.push(Source::Stdin);
    }

    let opts = Options {
        wrap: cli.wrap,
        hex: cli.hex,
        numbers: cli.numbers,
        tab: cli.tabs as usize,
        encoding: cli.encoding,
        follow: cli.follow,
        classic: cli.classic,
        regex: cli.regex,
        highlight,
        ansi: !cli.no_ansi,
        sound_view: cli.sound_view,
        octave_bands: cli.octave_bands,
    };

    let prefs = browser::Prefs::new(cli.wide)
        .sorted(cli.sort)
        .reversed(cli.reverse_sort)
        .hidden(cli.hidden)
        .colored(!cli.no_ls_colors)
        .previewing(cli.preview)
        .preprocessing_previews(!cli.no_preview_preprocess);
    if let Some(dir) = browse_dir {
        if !io::stdout().is_terminal() {
            eprintln!("lyst: the file browser needs a terminal");
            return ExitCode::from(2);
        }
        let browser = match browser::Browser::new(&dir, cli.classic, prefs) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("lyst: {}: {e}", dir.display());
                return ExitCode::FAILURE;
            }
        };
        let mut opts = opts;
        opts.follow = false;
        let mut ui = Ui::with_browser(browser, opts);
        ui.mouse = !cli.no_mouse;
        return run_tui(ui);
    }

    // Like `less`, behave like `cat` when output isn't a terminal.
    if !io::stdout().is_terminal() {
        return cat(&sources);
    }

    // Open the first file that loads; report the rest as we go.
    let mut first = None;
    for (i, s) in sources.iter().enumerate() {
        // Follow mode shows the file as it is, to keep reading as it grows.
        let loaded = if opts.follow && matches!(s, Source::Path(_)) {
            s.load()
        } else {
            s.open()
        };
        match loaded {
            Ok(d) => {
                first = Some((i, d));
                break;
            }
            Err(e) => eprintln!("lyst: {}: {e}", describe(s)),
        }
    }
    let Some((idx, doc)) = first else {
        return ExitCode::FAILURE;
    };

    let mut opts = opts;
    opts.follow &= matches!(sources[idx], Source::Path(_));

    // The terminal must be set up before App::new measures it.
    if let Err(e) = enter_terminal(!cli.no_mouse) {
        eprintln!("lyst: cannot set up terminal: {e}");
        return ExitCode::FAILURE;
    }
    install_panic_hook();

    let mut app = App::new(sources, idx, doc, opts);
    if let Some(n) = cli.line {
        app.goto_line(n);
    }
    if let Some(p) = &cli.search {
        app.set_search(p);
    }
    let mut ui = Ui::with_viewer(app, prefs);
    ui.mouse = !cli.no_mouse;
    run_tui_entered(ui)
}

fn run_tui(ui: Ui) -> ExitCode {
    if let Err(e) = enter_terminal(ui.mouse) {
        eprintln!("lyst: cannot set up terminal: {e}");
        return ExitCode::FAILURE;
    }
    install_panic_hook();
    run_tui_entered(ui)
}

fn run_tui_entered(mut ui: Ui) -> ExitCode {
    let result = run(&mut ui);
    leave_terminal();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lyst: {e}");
            ExitCode::FAILURE
        }
    }
}

fn install_panic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if data::panic_contained() {
            return; // caught, and reported as a failure to read the file
        }
        leave_terminal();
        prev_hook(info);
    }));
}

fn run(app: &mut Ui) -> io::Result<()> {
    let mut out = io::BufWriter::with_capacity(1 << 16, io::stdout());
    let mut dirty = true;
    let mut size = terminal::size()?;
    // LYST_EVENT_LOG=path records every input event, for diagnosing terminals.
    let mut log = std::env::var_os("LYST_EVENT_LOG").and_then(|p| std::fs::File::create(p).ok());
    while !app.done {
        if dirty {
            app.draw(&mut out)?;
            dirty = false;
        }
        let wait = if app.waiting() { 20 } else { 250 };
        if event::poll(Duration::from_millis(wait))? {
            let ev = event::read()?;
            if let Some(f) = &mut log {
                let _ = writeln!(f, "{ev:?}");
            }
            match ev {
                Event::Key(k) if k.kind != KeyEventKind::Release => app.on_key(k),
                // Motion events arrive constantly; only redraw when something changed.
                Event::Mouse(m) if !app.on_mouse(m) => continue,
                Event::Mouse(_) => {}
                Event::Resize(w, h) => {
                    size = (w, h);
                    app.resize(w, h);
                }
                _ => continue,
            }
            if let Some(path) = app.take_edit() {
                // Hand the terminal to the editor, then take it back.
                leave_terminal();
                let result = external::edit(&path);
                enter_terminal(app.mouse)?;
                app.edited(&path, result);
            }
            if let Some(dir) = app.take_shell() {
                // Likewise for a shell, on the normal screen.
                leave_terminal();
                let result = external::subshell(&dir);
                enter_terminal(app.mouse)?;
                app.shell_done(result);
            }
            // A slow preprocessor (or the editor) may have swallowed a resize.
            let now = terminal::size()?;
            if now != size {
                size = now;
                app.resize(now.0, now.1);
            }
            dirty = true;
        } else if app.tick() {
            dirty = true;
        }
    }
    Ok(())
}

fn enter_terminal(mouse: bool) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    picture::allow_graphics();
    sound::allow();
    picture::screen_changed();
    preprocess::set_feedback(preprocess::Feedback::Screen);
    execute!(
        io::stdout(),
        terminal::EnterAlternateScreen,
        terminal::DisableLineWrap,
        cursor::Hide
    )?;
    if mouse {
        execute!(io::stdout(), event::EnableMouseCapture)?;
    }
    Ok(())
}

fn leave_terminal() {
    preprocess::set_feedback(preprocess::Feedback::None);
    let _ = picture::hide(&mut io::stdout());
    let _ = execute!(
        io::stdout(),
        event::DisableMouseCapture,
        cursor::Show,
        terminal::EnableLineWrap,
        terminal::LeaveAlternateScreen
    );
    let _ = terminal::disable_raw_mode();
}

fn describe(s: &Source) -> String {
    match s {
        Source::Stdin => "<stdin>".into(),
        Source::Path(p) => p.display().to_string(),
    }
}

fn cat(sources: &[Source]) -> ExitCode {
    let mut out = io::stdout().lock();
    let mut code = ExitCode::SUCCESS;
    for s in sources {
        match s.load() {
            Ok(d) => {
                // Say when the output isn't the whole file (a compressed
                // file too large to hold) or isn't what was asked for.
                if let Some(n) = &d.note {
                    eprintln!("lyst: {}: {n}", describe(s));
                }
                if let Err(e) = d.copy_to(&mut out) {
                    return write_failed(e, code);
                }
            }
            Err(e) => {
                eprintln!("lyst: {}: {e}", describe(s));
                code = ExitCode::FAILURE;
            }
        }
    }
    match out.flush() {
        Ok(()) => code,
        Err(e) => write_failed(e, code),
    }
}

/// The exit status after standard output failed. A reader that stops early
/// (`lyst file | head`) is normal and quiet, as with `cat`; anything else (a
/// full disk, a file size limit) is an error, so output isn't silently cut
/// short.
fn write_failed(e: io::Error, code: ExitCode) -> ExitCode {
    if e.kind() == io::ErrorKind::BrokenPipe {
        return code;
    }
    eprintln!("lyst: write error: {e}");
    ExitCode::FAILURE
}
