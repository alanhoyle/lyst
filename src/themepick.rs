//! The theme picker (`K` in the viewer): every syntax-highlighting theme with
//! a line of code highlighted in it, in a panel over the bottom of the
//! screen, while the file above is shown in the selected theme.

use crate::app::{Painter, Style, Theme, span_style};
use crate::highlight::{self, HlConfig, SAMPLE, ThemeChoice};
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use std::io::{self, Write};
use unicode_width::UnicodeWidthStr;

/// What the viewer does after a key or mouse event in the picker.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    /// Nothing changed.
    Stay,
    /// The selection moved: show the file in the selected theme.
    Preview,
    /// Keep the selected theme.
    Keep,
    /// Go back to the theme in use before.
    Cancel,
}

pub struct ThemePicker {
    choices: Vec<ThemeChoice>,
    sel: usize,
    /// The theme in use when the picker opened.
    start: usize,
    /// The settings from before the picker opened, which Esc restores.
    pub saved: HlConfig,
    /// The first choice shown, as of the last frame.
    top: usize,
    /// How many choices fit, as of the last frame.
    shown: usize,
    /// The screen row of the first choice shown, as of the last frame.
    first_y: usize,
}

impl ThemePicker {
    pub fn new(saved: HlConfig) -> Self {
        let choices = highlight::theme_choices(saved.truecolor());
        let current = saved.current_theme();
        let start = choices
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(current))
            .unwrap_or(0);
        ThemePicker {
            choices,
            sel: start,
            start,
            saved,
            top: 0,
            shown: 1,
            first_y: 0,
        }
    }

    /// The selected theme's name.
    pub fn selected(&self) -> &str {
        &self.choices[self.sel].name
    }

    /// Whether the selection is still the theme that was in use.
    pub fn unchanged(&self) -> bool {
        self.sel == self.start
    }

    pub fn key(&mut self, k: KeyEvent) -> Pick {
        let last = self.choices.len() - 1;
        let page = self.shown.max(1);
        let to = match k.code {
            KeyCode::Enter => return Pick::Keep,
            KeyCode::Esc => return Pick::Cancel,
            KeyCode::Up => self.sel.saturating_sub(1),
            KeyCode::Down => (self.sel + 1).min(last),
            KeyCode::PageUp => self.sel.saturating_sub(page),
            KeyCode::PageDown => (self.sel + page).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::Char(c) => match self.next_starting_with(c) {
                Some(i) => i,
                None => return Pick::Stay,
            },
            _ => return Pick::Stay,
        };
        self.select(to)
    }

    /// The wheel moves the selection; a click selects the theme under it.
    pub fn mouse(&mut self, m: MouseEvent) -> Pick {
        match m.kind {
            MouseEventKind::ScrollDown => self.select((self.sel + 1).min(self.choices.len() - 1)),
            MouseEventKind::ScrollUp => self.select(self.sel.saturating_sub(1)),
            MouseEventKind::Down(MouseButton::Left) => {
                let y = m.row as usize;
                match y
                    .checked_sub(self.first_y)
                    .filter(|&r| r < self.shown)
                    .map(|r| self.top + r)
                {
                    Some(i) if i < self.choices.len() => self.select(i),
                    _ => Pick::Stay,
                }
            }
            _ => Pick::Stay,
        }
    }

    fn select(&mut self, i: usize) -> Pick {
        if i == self.sel {
            return Pick::Stay;
        }
        self.sel = i;
        Pick::Preview
    }

    /// The next theme after the selection whose name starts with `c`,
    /// ignoring case and wrapping around.
    fn next_starting_with(&self, c: char) -> Option<usize> {
        let n = self.choices.len();
        (1..=n).map(|d| (self.sel + d) % n).find(|&i| {
            self.choices[i]
                .name
                .chars()
                .next()
                .is_some_and(|f| f.eq_ignore_ascii_case(&c))
        })
    }

    /// How many of `rows` text rows the picker covers: a title and the
    /// choices, up to half the screen.
    pub fn height(&self, rows: usize) -> usize {
        (self.choices.len() + 1).min((rows / 2).max(6)).min(rows)
    }

    /// Draws the picker on screen rows `first_y..first_y + height`. `note`
    /// follows the selected theme's name in the title.
    pub fn draw(
        &mut self,
        out: &mut impl Write,
        first_y: usize,
        height: usize,
        width: usize,
        theme: &Theme,
        note: &str,
    ) -> io::Result<()> {
        let mut p = Painter::new(width);
        p.text(
            Style {
                bold: true,
                ..theme.status
            },
            &format!(" Theme: {}", self.selected()),
        );
        p.text(theme.status, note);
        p.finish(out, first_y, theme.status)?;

        self.first_y = first_y + 1;
        self.shown = height.saturating_sub(1);
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.shown > 0 && self.sel >= self.top + self.shown {
            self.top = self.sel + 1 - self.shown;
        }
        let name_w = self
            .choices
            .iter()
            .map(|c| c.name.width())
            .max()
            .unwrap_or(0);
        for row in 0..self.shown {
            let mut p = Painter::new(width);
            if let Some(c) = self.choices.get(self.top + row) {
                let selected = self.top + row == self.sel;
                let marker = if selected { '▸' } else { ' ' };
                let pad = " ".repeat(name_w - c.name.width());
                p.text(
                    if selected { theme.select } else { theme.text },
                    &format!("{marker} {}{pad} ", c.name),
                );
                p.text(theme.text, " ");
                match &c.path {
                    // User themes are made for their own syntaxes: name the
                    // file, as --list-themes does.
                    Some(path) => p.text(theme.hint, &path.display().to_string()),
                    // SAMPLE is ASCII, so bytes are columns.
                    None => {
                        for (i, ch) in SAMPLE.char_indices() {
                            if !p.put(span_style(theme.text, &c.sample, i), ch, 1) {
                                break;
                            }
                        }
                    }
                }
            }
            p.finish(out, self.first_y + row, theme.text)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn picker() -> ThemePicker {
        let mut p = ThemePicker::new(HlConfig::new(true, None, None).unwrap());
        // A frame sets where the choices are: title on row 10, choices from 11.
        p.draw(&mut Vec::new(), 10, 6, 80, &Theme::new(false), "")
            .unwrap();
        p
    }

    fn mouse(kind: MouseEventKind, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column: 5,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn opens_on_the_theme_in_use_and_moves_with_keys() {
        let mut p = picker();
        assert_eq!(p.selected(), "ansi");
        assert!(p.unchanged());
        assert_eq!(
            p.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            Pick::Stay,
            "already first"
        );
        assert_eq!(
            p.key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)),
            Pick::Preview
        );
        assert_eq!(p.sel, p.choices.len() - 1);
        assert_eq!(
            p.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Pick::Keep
        );
        assert_eq!(
            p.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Pick::Cancel
        );
    }

    #[test]
    fn letters_cycle_through_names_starting_with_them() {
        let mut p = picker();
        let c: Vec<usize> = (0..p.choices.len())
            .filter(|&i| p.choices[i].name.starts_with(['c', 'C']))
            .collect();
        assert!(c.len() > 1, "several Catppuccin themes");
        for &i in c.iter().chain(&c[..1]) {
            assert_eq!(
                p.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)),
                Pick::Preview
            );
            assert_eq!(p.sel, i);
        }
        assert_eq!(
            p.key(KeyEvent::new(KeyCode::Char('~'), KeyModifiers::NONE)),
            Pick::Stay
        );
    }

    #[test]
    fn clicks_select_the_theme_under_them_and_the_wheel_moves() {
        let mut p = picker();
        assert_eq!((p.first_y, p.shown), (11, 5));
        assert_eq!(
            p.mouse(mouse(MouseEventKind::Down(MouseButton::Left), 13)),
            Pick::Preview
        );
        assert_eq!(p.sel, 2);
        assert_eq!(
            p.mouse(mouse(MouseEventKind::Down(MouseButton::Left), 10)),
            Pick::Stay,
            "the title"
        );
        assert_eq!(
            p.mouse(mouse(MouseEventKind::Down(MouseButton::Left), 16)),
            Pick::Stay,
            "below the list"
        );
        assert_eq!(p.mouse(mouse(MouseEventKind::ScrollDown, 0)), Pick::Preview);
        assert_eq!(p.sel, 3);
        assert_eq!(p.mouse(mouse(MouseEventKind::ScrollUp, 0)), Pick::Preview);
        assert_eq!(p.sel, 2);
    }
}
