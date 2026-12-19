//! Switches between the file browser and the viewer.

use crate::app::{App, Options, Source};
use crate::browser::{Action, Browser, Prefs};
use crate::settings::Settings;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use crossterm::execute;
use std::io::{self, Write};

pub struct Ui {
    browser: Option<Browser>,
    viewer: Option<App>,
    /// Display settings, carried from one viewed file to the next.
    opts: Options,
    /// Browser settings used when a browser is (re)opened.
    prefs: Prefs,
    /// Whether the terminal is reporting mouse events to us.
    pub mouse: bool,
    pub done: bool,
}

impl Ui {
    pub fn with_viewer(app: App, prefs: Prefs) -> Self {
        let opts = app.options().clone();
        Ui {
            browser: None,
            viewer: Some(app),
            opts,
            prefs,
            mouse: false,
            done: false,
        }
    }

    pub fn with_browser(mut browser: Browser, opts: Options) -> Self {
        browser.set_options(opts.clone());
        let prefs = browser.prefs();
        Ui {
            browser: Some(browser),
            viewer: None,
            opts,
            prefs,
            mouse: false,
            done: false,
        }
    }

    pub fn draw(&mut self, out: &mut impl Write) -> io::Result<()> {
        match (&mut self.viewer, &mut self.browser) {
            (Some(v), _) => {
                v.mouse = self.mouse;
                v.draw(out)
            }
            (None, Some(b)) => {
                // The viewer may have left a picture on screen.
                crate::picture::hide(out)?;
                b.draw(out)
            }
            (None, None) => Ok(()),
        }
    }

    pub fn resize(&mut self, w: u16, h: u16) {
        if let Some(v) = &mut self.viewer {
            v.resize(w, h);
        }
        if let Some(b) = &mut self.browser {
            b.resize(w, h);
        }
    }

    /// Whether something will change soon without input (a preview being
    /// read), so the caller checks back sooner than usual.
    pub fn waiting(&self) -> bool {
        match &self.viewer {
            Some(v) => v.waiting(),
            None => self.browser.as_ref().is_some_and(Browser::waiting),
        }
    }

    pub fn tick(&mut self) -> bool {
        match (&mut self.viewer, &mut self.browser) {
            (Some(v), _) => v.tick(),
            (None, Some(b)) => b.tick(),
            (None, None) => false,
        }
    }

    pub fn on_key(&mut self, k: KeyEvent) {
        if k.code == KeyCode::F(9) {
            return self.toggle_mouse();
        }
        if is_save_key(&k) {
            return self.save_settings();
        }
        if let Some(v) = &mut self.viewer {
            v.on_key(k);
            if v.quit {
                self.close_viewer();
            }
            return;
        }
        if let Some(b) = &mut self.browser {
            match b.on_key(k) {
                Action::Quit => self.done = true,
                Action::Open => self.open_selected(),
                Action::None => {}
            }
        }
    }

    /// Returns true if the event changed anything.
    pub fn on_mouse(&mut self, m: MouseEvent) -> bool {
        if !self.mouse {
            return false;
        }
        if let Some(v) = &mut self.viewer {
            let handled = v.on_mouse(m);
            if v.quit {
                self.close_viewer();
            }
            return handled;
        }
        let Some(b) = &mut self.browser else {
            return false;
        };
        match b.on_mouse(m) {
            None => false,
            Some(Action::Open) => {
                self.open_selected();
                true
            }
            Some(Action::Quit) => {
                self.done = true;
                true
            }
            Some(Action::None) => true,
        }
    }

    /// A file the viewer or browser wants edited, if any.
    pub fn take_edit(&mut self) -> Option<std::path::PathBuf> {
        match (&mut self.viewer, &mut self.browser) {
            (Some(v), _) => v.want_edit.take(),
            (None, Some(b)) => b.want_edit.take(),
            (None, None) => None,
        }
    }

    /// A directory the browser wants a shell in, if any.
    pub fn take_shell(&mut self) -> Option<std::path::PathBuf> {
        match (&self.viewer, &mut self.browser) {
            (None, Some(b)) => b.want_shell.take(),
            _ => None,
        }
    }

    /// After the shell run for `take_shell` exits.
    pub fn shell_done(&mut self, result: io::Result<std::process::ExitStatus>) {
        if let (None, Some(b)) = (&self.viewer, &mut self.browser) {
            b.shell_done(result);
        }
    }

    /// After the editor run for `take_edit` exits.
    pub fn edited(&mut self, path: &std::path::Path, result: io::Result<std::process::ExitStatus>) {
        match (&mut self.viewer, &mut self.browser) {
            (Some(v), _) => v.edited(result),
            (None, Some(b)) => b.edited(path, result),
            (None, None) => {}
        }
    }

    /// The settings in effect now, as a save records them.
    pub fn settings(&self) -> Settings {
        let opts = self.viewer.as_ref().map_or(&self.opts, |v| v.options());
        let prefs = self.browser.as_ref().map_or(self.prefs, |b| b.prefs());
        Settings {
            wrap: opts.wrap,
            numbers: opts.numbers,
            tabs: opts.tab,
            encoding: opts.encoding,
            regex: opts.regex,
            highlight: opts.highlight.enabled,
            theme: opts.highlight.theme_name().map(String::from),
            ansi: opts.ansi,
            mouse: self.mouse,
            classic: opts.classic,
            wide: prefs.wide,
            preview: prefs.preview,
            sort: prefs.sort(),
            reverse_sort: prefs.reverse(),
            hidden: prefs.show_hidden(),
            sound_view: opts.sound_view,
            octave_bands: opts.octave_bands,
        }
    }

    /// Ctrl-S or Alt-C: saves the settings in effect to the settings file.
    fn save_settings(&mut self) {
        let result = match crate::settings::path() {
            Some(p) => self
                .settings()
                .save(&p)
                .map(|()| p)
                .map_err(|e| e.to_string()),
            None => Err("no home directory to keep settings in (set LYST_CONFIG_DIR)".into()),
        };
        let (msg, ok) = match result {
            Ok(p) => (
                format!("Settings saved to {}", crate::settings::shown(&p)),
                true,
            ),
            Err(e) => (format!("Can't save settings: {e}"), false),
        };
        match (&mut self.viewer, &mut self.browser, ok) {
            (Some(v), _, true) => v.flash(msg),
            (Some(v), _, false) => v.error(msg),
            (None, Some(b), true) => b.flash(msg),
            (None, Some(b), false) => b.error(msg),
            _ => {}
        }
    }

    fn toggle_mouse(&mut self) {
        self.mouse = !self.mouse;
        let r = if self.mouse {
            execute!(io::stdout(), EnableMouseCapture)
        } else {
            execute!(io::stdout(), DisableMouseCapture)
        };
        let msg = match (r, self.mouse) {
            (Err(e), _) => format!("Mouse: {e}"),
            (Ok(()), true) => "Mouse on (F9 to turn off and select text)".into(),
            (Ok(()), false) => {
                "Mouse off: the terminal can select text (F9 to turn back on)".into()
            }
        };
        match (&mut self.viewer, &mut self.browser) {
            (Some(v), _) => v.flash(msg),
            (None, Some(b)) => b.flash(msg),
            _ => {}
        }
    }

    fn close_viewer(&mut self) {
        let mut v = self.viewer.take().expect("viewer is open");
        self.opts = v.options().clone();
        self.opts.follow = false;
        if let Some((dir, select)) = v.want_browser.take() {
            if let Some(b) = &self.browser {
                self.prefs = b.prefs();
            }
            match Browser::new(&dir, self.opts.classic, self.prefs) {
                Ok(mut b) => {
                    b.set_options(self.opts.clone());
                    if let Some(name) = select {
                        b.select_name(&name);
                    }
                    self.browser = Some(b);
                }
                Err(e) => {
                    v.quit = false;
                    v.error(format!("{}: {e}", dir.display()));
                    self.viewer = Some(v);
                }
            }
            return;
        }
        match &mut self.browser {
            Some(b) if !v.quit_all => {
                b.set_options(self.opts.clone());
                b.refresh();
                if let Some(p) = v.current_path() {
                    b.select_path(p);
                }
            }
            _ => self.done = true,
        }
    }

    fn open_selected(&mut self) {
        let b = self.browser.as_mut().expect("browser is open");
        let (files, idx) = b.file_list();
        // The preview's document, if it's all there, and where it's scrolled.
        let (shown, line) = b.take_preview(&files[idx]);
        let sources: Vec<Source> = files.into_iter().map(Source::Path).collect();
        match shown.map_or_else(|| sources[idx].load(), Ok) {
            Ok(doc) => {
                let mut app = App::new(sources, idx, doc, self.opts.clone());
                if let Some(n) = line.filter(|&n| n > 1) {
                    app.goto_line(n);
                }
                app.from_browser = true;
                self.viewer = Some(app);
            }
            Err(e) => b.error(format!("{e}")),
        }
    }
}

/// Ctrl-S, or Alt-C as in LIST.
fn is_save_key(k: &KeyEvent) -> bool {
    match k.code {
        KeyCode::Char('s' | 'S') => k.modifiers.contains(KeyModifiers::CONTROL),
        KeyCode::Char('c' | 'C') => k.modifiers.contains(KeyModifiers::ALT),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Document;
    use crate::encoding::Encoding;

    fn key(c: char, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), m)
    }

    #[test]
    fn settings_follow_what_was_toggled() {
        let opts = Options {
            wrap: false,
            hex: false,
            numbers: false,
            tab: 4,
            encoding: Encoding::Utf8,
            follow: false,
            classic: true,
            regex: false,
            highlight: crate::highlight::HlConfig::new(true, None, None).unwrap(),
            ansi: true,
            sound_view: crate::scope::SoundView::Analyzer,
            octave_bands: Some(3),
        };
        let mut app = App::new(
            vec![Source::Stdin],
            0,
            Document::from_bytes("t", b"x\n".to_vec()),
            opts,
        );
        app.resize(80, 25);
        let mut ui = Ui::with_viewer(
            app,
            Prefs::new(true)
                .sorted(crate::browser::Sort::Size)
                .previewing(true),
        );
        for c in ['w', '#', 'E', 'S', 'R'] {
            ui.on_key(key(c, KeyModifiers::NONE));
        }
        let s = ui.settings();
        assert!(s.wrap && s.numbers && s.regex && !s.highlight && s.classic && s.wide);
        assert_eq!(
            (s.tabs, s.encoding, s.sort, s.mouse),
            (4, Encoding::Cp437, crate::browser::Sort::Size, false)
        );
        assert_eq!(
            s.options(),
            [
                "--wrap",
                "--numbers",
                "--regex",
                "--no-syntax",
                "--no-mouse",
                "--classic",
                "--wide",
                "--preview",
                "--tabs=4",
                "--encoding=cp437",
                "--sort=size",
                "--sound-view=analyzer",
                "--octave-bands=3"
            ]
        );
    }

    #[test]
    fn enter_views_the_file_where_its_preview_was_scrolled() {
        let dir = std::env::temp_dir().join(format!("lyst-ui-preview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lines: String = (1..=100).map(|i| format!("{i}\n")).collect();
        std::fs::write(dir.join("a.txt"), lines).unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false).previewing(true)).unwrap();
        b.resize(120, 12);
        let mut ui = Ui::with_browser(b, crate::app::test_options());
        let mut out = Vec::new();
        ui.draw(&mut out).unwrap();
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ui.waiting() && std::time::Instant::now() < give_up {
            std::thread::sleep(std::time::Duration::from_millis(5));
            ui.tick();
        }
        ui.draw(&mut out).unwrap();
        ui.on_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT));
        ui.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(ui.viewer.as_ref().map(App::top_line), Some(9));
    }

    #[test]
    fn save_keys() {
        assert!(is_save_key(&key('s', KeyModifiers::CONTROL)));
        assert!(is_save_key(&key('c', KeyModifiers::ALT)));
        assert!(!is_save_key(&key('s', KeyModifiers::NONE)));
        assert!(
            !is_save_key(&key('c', KeyModifiers::CONTROL)),
            "Ctrl-C isn't a save"
        );
    }
}
