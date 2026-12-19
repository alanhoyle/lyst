//! Directory browser shown when lyst is started without a file.

use crate::app::{App, Options, Painter, Style, Theme};
use crate::findfiles::Walk;
use crate::goto::DirPrompt;
use crate::usage::Usage;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use crossterm::{cursor, queue, terminal};
use std::cmp::Ordering;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The narrowest window the preview pane is shown in.
const PREVIEW_MIN_WIDTH: usize = 90;

/// How many previews are kept to show again.
const PREVIEWS_KEPT: usize = 8;

/// The narrowest window the parent folder's column is shown in, left of
/// the list, when the preview pane is on.
const COLUMNS_MIN_WIDTH: usize = 100;

/// The narrowest the list gets beside the preview pane.
const LIST_MIN_WIDTH: usize = 20;

/// The list's details after the name, as wide as they take: a size (at
/// most 5 wide; see human_size), a date (see short_time) and permissions.
const SIZE_W: usize = 6; // " 12.3M"
const DATE_W: usize = 14; // "  Nov 27 09:00"
const PERMS_W: usize = 11; // "  rwxr-xr-x"

/// The room names keep, if they're that long, before the list's details
/// are dropped to make it.
const NAME_ROOM: usize = 24;

/// Browser settings that persist when the browser is reopened.
#[derive(Clone, Copy)]
pub struct Prefs {
    sort: Sort,
    /// Sort in the opposite order (directories still come first).
    reverse: bool,
    show_hidden: bool,
    /// Names only, in as many columns as fit, instead of the list with
    /// sizes and dates.
    pub wide: bool,
    /// Color names by file type as ls does.
    colors: bool,
    /// Show the selected file in a pane beside the list.
    pub preview: bool,
    /// Run the input preprocessor for previews.
    preview_preprocess: bool,
}

impl Prefs {
    pub fn new(wide: bool) -> Self {
        Prefs {
            sort: Sort::Name,
            reverse: false,
            show_hidden: false,
            wide,
            colors: true,
            preview: false,
            preview_preprocess: true,
        }
    }

    pub fn previewing(self, preview: bool) -> Self {
        Prefs { preview, ..self }
    }

    pub fn preprocessing_previews(self, preview_preprocess: bool) -> Self {
        Prefs {
            preview_preprocess,
            ..self
        }
    }

    pub fn colored(self, colors: bool) -> Self {
        Prefs { colors, ..self }
    }

    pub fn sorted(self, sort: Sort) -> Self {
        Prefs { sort, ..self }
    }

    pub fn reversed(self, reverse: bool) -> Self {
        Prefs { reverse, ..self }
    }

    pub fn hidden(self, show_hidden: bool) -> Self {
        Prefs {
            show_hidden,
            ..self
        }
    }

    pub fn sort(&self) -> Sort {
        self.sort
    }

    pub fn reverse(&self) -> bool {
        self.reverse
    }

    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Sort {
    Name,
    Ext,
    Size,
    Date,
}

impl Sort {
    fn next(self) -> Self {
        match self {
            Sort::Name => Sort::Ext,
            Sort::Ext => Sort::Size,
            Sort::Size => Sort::Date,
            Sort::Date => Sort::Name,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Ext => "extension",
            Sort::Size => "size",
            Sort::Date => "date",
        }
    }
}

pub(crate) struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    is_link: bool,
    /// None when unknown, as for an entry that couldn't be examined.
    size: Option<u64>,
    modified: Option<SystemTime>,
    /// Unix permission bits; None elsewhere.
    mode: Option<u32>,
    /// Unix owner and group ids; None elsewhere.
    owner: Option<(u32, u32)>,
    /// The name's style by file type, as ls colors it.
    color: Option<Style>,
}

impl Entry {
    /// An entry with its size, date, permissions and owner from `meta`, if
    /// it could be examined.
    fn new(
        name: String,
        path: PathBuf,
        is_dir: bool,
        is_link: bool,
        meta: Option<&fs::Metadata>,
        color: Option<Style>,
    ) -> Self {
        Entry {
            name,
            path,
            is_dir,
            is_link,
            size: meta.map(fs::Metadata::len),
            modified: meta.and_then(|m| m.modified().ok()),
            mode: meta.and_then(unix_mode),
            owner: meta.and_then(unix_owner),
            color,
        }
    }

    /// Name as shown in the listing.
    /// Its size and modification time, to tell whether a kept preview of
    /// it still holds.
    fn stamp(&self) -> crate::preview::Stamp {
        (self.size, self.modified)
    }

    pub(crate) fn label(&self) -> String {
        if self.is_dir && self.name != ".." {
            format!("{}/", self.name)
        } else if self.is_link {
            format!("{}@", self.name)
        } else {
            self.name.clone()
        }
    }

    fn ext(&self) -> String {
        Path::new(&self.name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    }
}

/// How folders are listed: in the list, the parent folder's column, and
/// the preview of a folder.
#[derive(Clone)]
pub(crate) struct Listing {
    hidden: bool,
    sort: Sort,
    reverse: bool,
    /// ls's colors, and the style they're laid over.
    colors: Option<(Arc<crate::filecolors::FileColors>, Style)>,
}

impl Listing {
    /// By name, uncolored; `hidden` says whether dotfiles are listed.
    #[cfg(test)]
    pub(crate) fn plain(hidden: bool) -> Listing {
        Listing {
            hidden,
            sort: Sort::Name,
            reverse: false,
            colors: None,
        }
    }
}

/// A folder's entries as read by `read_entries`.
pub(crate) struct Listed {
    pub entries: Vec<Entry>,
    /// Whether there were more than were read.
    pub more: bool,
    /// How many entries couldn't be examined, and the first error.
    unexamined: Option<(usize, io::Error)>,
}

/// Reads up to `limit` of `dir`'s entries, sorted as `l` says: directories
/// first, in either order.
pub(crate) fn read_entries(dir: &Path, l: &Listing, limit: usize) -> io::Result<Listed> {
    let mut entries = Vec::new();
    let mut unexamined: Option<(usize, io::Error)> = None;
    let mut more = false;
    for e in fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !l.hidden && name.starts_with('.') {
            continue;
        }
        if entries.len() == limit {
            more = true;
            break;
        }
        let path = e.path();
        let is_link = e.file_type().is_ok_and(|t| t.is_symlink());
        // Follow symlinks so links to directories behave like directories.
        let meta = match fs::metadata(&path).or_else(|_| e.metadata()) {
            Ok(meta) => meta,
            Err(err) => {
                // A directory that can be read but not searched (r-- with
                // no x) lists names but can't stat them: show the names
                // with what the listing itself says.
                match &mut unexamined {
                    Some((n, _)) => *n += 1,
                    None => unexamined = Some((1, err)),
                }
                let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
                entries.push(Entry::new(name, path, is_dir, is_link, None, None));
                continue;
            }
        };
        let color = l.colors.as_ref().and_then(|(c, base)| c.entry(&e, *base));
        entries.push(Entry::new(
            name,
            path,
            meta.is_dir(),
            is_link,
            Some(&meta),
            color,
        ));
    }
    let (sort, reverse) = (l.sort, l.reverse);
    entries.sort_by(|a, b| {
        // Directories come first, in either order.
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
            let order = match sort {
                // Directory sizes and extensions aren't meaningful; keep them alphabetical.
                _ if a.is_dir => Ordering::Equal,
                Sort::Name => Ordering::Equal,
                Sort::Ext => a.ext().cmp(&b.ext()),
                Sort::Size => b.size.cmp(&a.size),
                Sort::Date => b.modified.cmp(&a.modified),
            }
            .then_with(by_name);
            if reverse { order.reverse() } else { order }
        })
    });
    Ok(Listed {
        entries,
        more,
        unexamined,
    })
}

pub const HELP: &str = "\
lyst file browser

MOVING AROUND
  Up / Down, PgUp / PgDn    move the selection
  Home / End                first / last entry
  Enter or Right            open a directory, or view a file
  Left or Backspace         up to the parent directory
  ~                         your home directory
  -                         back to the previous directory (again: return)
  / name                    jump to the entry starting with name;
                            / again: next match, Enter opens, Esc stops
  J                         type a directory to go to, with Tab completion;
                            empty, it lists recent directories (kept
                            between runs), Up/Down or Tab to pick one
  F                         find files and directories by name anywhere
                            below here: words typed must all appear in the
                            path; Up/Down pick, Enter opens, Esc returns

FILES
  Space                     tag the file (then Enter views just the tagged
                            files, [ and ] stepping through them); Esc
                            clears the tags
  E or V                    edit the file in $VISUAL or $EDITOR
  O                         open in its default application
  W                         open in the default web browser
  U                         disk usage of the file or directory
  Y                         copy the full path to the clipboard
  #                         a shell in this directory ($SHELL); exit it to
                            come back

DISPLAY
  F2                        sort by name, extension, size or date
  R                         reverse the sort (directories stay first)
  F3                        show or hide dotfiles
  F4                        names only, in as many columns as fit, or
                            the list with sizes and dates; across
                            columns, Left and Right move between them
                            (beside the preview, it's always a list)
  F5 or Ctrl-R              reread the directory
  P or F6                   show the selected file in a pane beside the
                            list (in windows at least 90 columns wide);
                            as in Finder, the list is then just names,
                            with sizes or dates when sorted by them
                            (the bottom line has the selection's details),
                            a folder's size is counted for its title,
                            and Left and Right go up and open;
                            from 100 columns, the parent folder shows on
                            the left too, like Finder's column view
  Shift + arrows, PgUp,     scroll the preview (the mouse wheel over it
    PgDn, Home or End       does too)

OTHER
  h, F1 or ?                this help
  F9                        mouse on/off
  Ctrl-S or Alt-C           save the settings (sort, dotfiles, columns,
                            preview, and the viewer's) as the defaults for
                            next time
  Q or Esc                  quit
";

/// Most results a find lists.
const FIND_SHOWN: usize = 2000;

/// The recursive find, while active.
struct Find {
    walk: Walk,
    input: String,
    /// Matches in all, of which `entries` shows up to `FIND_SHOWN`.
    total: usize,
    /// Paths found when the results were last updated.
    seen: usize,
    walking: bool,
    /// The directory listing to return to: entries, selection, scroll.
    saved: (Vec<Entry>, usize, usize),
}

pub enum Action {
    None,
    Open,
    Quit,
}

pub struct Browser {
    dir: PathBuf,
    entries: Vec<Entry>,
    sel: usize,
    top: usize,
    sort: Sort,
    /// Sort in the opposite order; directories still come first.
    reverse: bool,
    show_hidden: bool,
    wide: bool,
    /// Whether the preview pane is on (it's hidden in narrow windows).
    preview: bool,
    /// The selected entry's preview, while the pane is shown.
    pane: Option<crate::preview::Preview>,
    /// Reads previews in the background.
    loader: crate::preview::Loader,
    /// Recent previews, most recent first, to show again without reading.
    cache: std::collections::VecDeque<crate::preview::Preview>,
    /// Whether the pane says it's loading (to redraw when that changes).
    said_loading: bool,
    /// Whether images are drawn in 24-bit color.
    truecolor: bool,
    /// The viewer's display settings, for previews; no pane until they're set.
    opts: Option<Options>,
    /// The name prefix being typed after `/`, while jumping.
    jump: Option<String>,
    /// Set when the user asks to edit the selected file; the caller runs
    /// the editor.
    pub want_edit: Option<PathBuf>,
    /// Set when the user asks for a shell here; the caller runs it.
    pub want_shell: Option<PathBuf>,
    /// A binary file the user was warned about; editing it again goes ahead.
    edit_warned: Option<PathBuf>,
    /// The "go to directory" prompt, while open.
    goto: Option<DirPrompt>,
    /// Disk usage being counted (or counted) for the selected entry.
    usage: Option<Usage>,
    /// The selected folder's size, counted for the preview pane's title.
    pane_usage: Option<Usage>,
    /// Folders' sizes counted to the end, most recent first, to show again
    /// at once; F5 forgets them.
    sizes_kept: std::collections::VecDeque<(PathBuf, crate::usage::Totals)>,
    /// Recently visited directories, most recent first.
    history: Vec<PathBuf>,
    /// Tagged files, in the order they were tagged.
    tags: Vec<PathBuf>,
    find: Option<Find>,
    /// The help page's scroll position, while shown.
    help: Option<usize>,
    /// Text to put on the clipboard with the next frame (OSC 52).
    clipboard: Option<String>,
    /// Entry and time of the last left click, for double-click detection.
    last_click: Option<(usize, Instant)>,
    message: Option<(String, bool)>,
    theme: Theme,
    /// ls's colors, unless turned off or in classic colors.
    colors: Option<Arc<crate::filecolors::FileColors>>,
    /// The parent folder's entries for its column, once read: the folder
    /// they're from, and them.
    parent_list: Option<(PathBuf, Vec<Entry>)>,
    width: usize,
    height: usize,
}

impl Browser {
    pub fn new(dir: &Path, classic: bool, prefs: Prefs) -> io::Result<Self> {
        let (w, h) = terminal::size().unwrap_or((80, 25));
        let mut b = Browser {
            dir: crate::paths::canonicalize(dir)?,
            entries: Vec::new(),
            sel: 0,
            top: 0,
            sort: prefs.sort,
            reverse: prefs.reverse,
            show_hidden: prefs.show_hidden,
            wide: prefs.wide,
            preview: prefs.preview,
            pane: None,
            loader: crate::preview::Loader::new(crate::job::Limits {
                preprocess: prefs.preview_preprocess,
                ..crate::job::Limits::PREVIEW
            }),
            said_loading: false,
            truecolor: crate::picture::truecolor(),
            cache: std::collections::VecDeque::new(),
            opts: None,
            jump: None,
            usage: None,
            pane_usage: None,
            sizes_kept: std::collections::VecDeque::new(),
            goto: None,
            want_edit: None,
            want_shell: None,
            edit_warned: None,
            history: Vec::new(),
            tags: Vec::new(),
            find: None,
            help: None,
            clipboard: None,
            last_click: None,
            message: None,
            theme: Theme::new(classic),
            colors: (prefs.colors && !classic)
                .then(|| Arc::new(crate::filecolors::FileColors::from_env())),
            parent_list: None,
            width: w as usize,
            height: h as usize,
        };
        b.load()?;
        b.history = crate::history::record(&[], &b.dir);
        // Land on the first real entry rather than "..".
        if b.entries.len() > 1 && b.entries[0].name == ".." {
            b.sel = 1;
        }
        Ok(b)
    }

    fn load(&mut self) -> io::Result<()> {
        let Listed {
            mut entries,
            unexamined,
            ..
        } = read_entries(&self.dir, &self.listing(), usize::MAX)?;
        if let Some(parent) = self.dir.parent() {
            let meta = fs::metadata(parent).ok();
            let color = self.colors.as_ref().and_then(|c| c.dir(self.theme.text));
            let up = Entry::new(
                "..".into(),
                parent.to_path_buf(),
                true,
                false,
                meta.as_ref(),
                color,
            );
            entries.insert(
                0,
                Entry {
                    size: None,
                    modified: None,
                    ..up
                },
            );
        }
        self.entries = entries;
        self.sel = self.sel.min(self.entries.len().saturating_sub(1));
        if let Some((n, err)) = unexamined {
            let what = if n == 1 {
                "1 entry".to_string()
            } else {
                format!("{n} entries")
            };
            self.error(format!(
                "{}: can't examine {what}: {err}",
                self.dir.display()
            ));
        }
        Ok(())
    }

    /// How folders are listed, as now set.
    fn listing(&self) -> Listing {
        Listing {
            hidden: self.show_hidden,
            sort: self.sort,
            reverse: self.reverse,
            colors: self.colors.clone().map(|c| (c, self.theme.text)),
        }
    }

    /// Re-reads the directory, keeping the selection on the same name.
    pub fn refresh(&mut self) {
        self.forget_previews();
        self.parent_list = None;
        self.pane_usage = None;
        self.sizes_kept.clear();
        if self.find.is_some() {
            return self.update_find(true);
        }
        let name = self.entries.get(self.sel).map(|e| e.name.clone());
        if let Err(e) = self.load() {
            self.error(format!("{}: {e}", self.dir.display()));
        }
        if let Some(n) = name {
            self.select_name(&n);
        }
    }

    pub fn select_name(&mut self, name: &str) {
        if let Some(i) = self.entries.iter().position(|e| e.name == name) {
            self.sel = i;
        }
    }

    pub fn select_path(&mut self, path: &Path) {
        if self.find.is_some() {
            if let Some(i) = self.entries.iter().position(|e| e.path == path) {
                self.sel = i;
            }
            return;
        }
        if path.parent() == Some(self.dir.as_path())
            && let Some(n) = path.file_name()
        {
            self.select_name(&n.to_string_lossy());
        }
    }

    pub fn resize(&mut self, w: u16, h: u16) {
        if (w as usize, h as usize) != (self.width, self.height) {
            // Directory previews list as many names as fit, and pictures
            // are scaled to the pane.
            self.forget_previews();
        }
        self.width = w as usize;
        self.height = h as usize;
    }

    /// Drops the preview shown and those kept, to read them again.
    fn forget_previews(&mut self) {
        self.pane = None;
        self.cache.clear();
        self.loader.cancel();
    }

    /// The preview of `path`, if it's shown, for the viewer: its document if
    /// it's complete (see `Preview::complete`), and the line it's scrolled
    /// to.
    pub fn take_preview(&mut self, path: &Path) -> (Option<crate::doc::Document>, Option<usize>) {
        let Some(pane) = self.pane.take_if(|p| p.path == path) else {
            return (None, None);
        };
        let crate::preview::Content::View(app) = pane.content else {
            return (None, None);
        };
        let line = app.top_line();
        (pane.complete.then(|| app.into_document()), Some(line))
    }

    pub fn flash(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), false));
    }

    pub fn error(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), true));
    }

    /// The files to view, plus the index of the selected one: the tagged
    /// files if any, else all plain files in the listing.
    pub fn file_list(&self) -> (Vec<PathBuf>, usize) {
        if !self.tags.is_empty() {
            let sel = self.entries.get(self.sel).map(|e| &e.path);
            let idx = self.tags.iter().position(|t| Some(t) == sel).unwrap_or(0);
            return (self.tags.clone(), idx);
        }
        let mut idx = 0;
        let mut files = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if !e.is_dir {
                if i == self.sel {
                    idx = files.len();
                }
                files.push(e.path.clone());
            }
        }
        (files, idx)
    }

    pub fn prefs(&self) -> Prefs {
        Prefs {
            sort: self.sort,
            reverse: self.reverse,
            show_hidden: self.show_hidden,
            wide: self.wide,
            colors: self.colors.is_some(),
            preview: self.preview,
            preview_preprocess: self.loader.preprocesses(),
        }
    }

    /// The viewer's display settings (encoding, tabs, highlighting, ...),
    /// which previews use.
    pub fn set_options(&mut self, opts: Options) {
        self.opts = Some(opts);
        self.forget_previews();
    }

    /// Whether the preview pane is shown: on, the window wide enough for
    /// it, and no help page over everything.
    fn pane_shown(&self) -> bool {
        self.preview
            && self.opts.is_some()
            && self.help.is_none()
            && self.width >= PREVIEW_MIN_WIDTH
    }

    /// The width of the parent folder's column, when it's shown: with the
    /// preview pane, in a window wide enough for three columns, for a
    /// folder that has a parent, and not while finding (whose matches are
    /// from many folders).
    fn parent_width(&self) -> Option<usize> {
        let shown = self.pane_shown()
            && self.width >= COLUMNS_MIN_WIDTH
            && self.find.is_none()
            && self.dir.parent().is_some();
        shown.then(|| (self.width / 6).clamp(16, 30))
    }

    /// The preview pane's first column and width, when it's shown: half of
    /// what the parent folder's column leaves.
    fn pane_area(&self) -> Option<(usize, usize)> {
        if !self.pane_shown() {
            return None;
        }
        let left = self.parent_width().map_or(0, |w| w + 1);
        let rest = self.width - left;
        // Beside the preview, as in Finder's columns, the list is just names,
        // and what it's sorted by if that's a size or date, as wide as they
        // need up to half; the preview has the rest.
        let sorted_by = self.sorted_detail_width();
        let least = LIST_MIN_WIDTH + sorted_by;
        let list = (self.name_width() + 2 + sorted_by).clamp(least, (rest / 2).max(least));
        // One column between them for the divider.
        Some((left + list + 1, rest - list - 1))
    }

    /// The file list's first column and width: between the parent folder's
    /// column and the preview pane, if they're shown.
    fn list_area(&self) -> (usize, usize) {
        let x = self.parent_width().map_or(0, |w| w + 1);
        (x, self.pane_area().map_or(self.width, |(px, _)| px - 1) - x)
    }

    fn list_width(&self) -> usize {
        self.list_area().1
    }

    /// The widest name in the listing, as labeled.
    fn name_width(&self) -> usize {
        let label =
            |e: &Entry| e.name.width() + usize::from(e.is_link || (e.is_dir && e.name != ".."));
        self.entries.iter().map(label).max().unwrap_or(0)
    }

    /// Which details the list shows after names, `width` wide: size, date
    /// and permissions. Names keep room for the longest of them, up to
    /// NAME_ROOM; past that, permissions go first, then the date, then the
    /// size.
    fn details(&self, width: usize) -> (bool, bool, bool) {
        let room = self.name_width().min(NAME_ROOM) + 2;
        let fits = |w: usize| width >= room + w;
        if self.pane_area().is_some() {
            // Beside the preview, just names, and the size or date if that's
            // what the list is sorted by; the bottom line has the rest.
            let w = self.sorted_detail_width();
            return (
                self.sort == Sort::Size && fits(w),
                self.sort == Sort::Date && fits(w),
                false,
            );
        }
        (
            fits(SIZE_W),
            fits(SIZE_W + DATE_W),
            cfg!(unix) && fits(SIZE_W + DATE_W + PERMS_W),
        )
    }

    /// The width of the size or date column that the list beside the
    /// preview adds when it's sorted by that; none for names.
    fn sorted_detail_width(&self) -> usize {
        match self.sort {
            Sort::Size => SIZE_W,
            Sort::Date => DATE_W,
            Sort::Name | Sort::Ext => 0,
        }
    }

    /// Whether the list leaves out sizes or dates, which the bottom line
    /// then shows for the selection (always beside the preview).
    fn hides_details(&self) -> bool {
        self.grid_shown() || self.pane_area().is_some() || !self.details(self.list_width()).1
    }

    /// Whether names show in columns (F4): when it's on and the preview
    /// isn't shown. Beside the preview, as in Finder's columns, it's a list,
    /// and Left and Right go up and open.
    fn grid_shown(&self) -> bool {
        self.wide && self.pane_area().is_none()
    }

    /// Scrolls the preview shown with `scroll`; false if none is shown or
    /// `scroll` doesn't apply.
    fn scroll_preview(&mut self, scroll: impl FnOnce(&mut App) -> bool) -> bool {
        if self.pane_area().is_none() {
            return false;
        }
        match self.pane.as_mut().map(|p| &mut p.content) {
            Some(crate::preview::Content::View(app)) => scroll(app),
            _ => false,
        }
    }

    fn toggle_preview(&mut self) {
        self.preview = !self.preview;
        self.pane = None;
        if self.preview && self.width < PREVIEW_MIN_WIDTH {
            self.flash(format!(
                "The preview shows in windows at least {PREVIEW_MIN_WIDTH} columns wide"
            ));
        }
    }

    /// Column width and column count for the wide view.
    fn grid(&self) -> (usize, usize) {
        if !self.grid_shown() {
            return (self.width, 1);
        }
        let longest = self
            .entries
            .iter()
            .map(|e| e.label().width())
            .max()
            .unwrap_or(1);
        let avail = self.list_width().saturating_sub(1).max(1);
        let colw = (longest + 2).clamp(8, 34).min(avail);
        (colw, (avail / colw).max(1))
    }

    fn rows(&self) -> usize {
        self.height.saturating_sub(2).max(1)
    }

    fn chdir(&mut self, dir: PathBuf, select: Option<String>) {
        let old = std::mem::replace(&mut self.dir, dir);
        let left = std::mem::take(&mut self.entries);
        if let Err(e) = self.load() {
            let msg = format!("{}: {e}", self.dir.display());
            self.dir = old;
            self.entries = left;
            return self.error(msg);
        }
        // Going into a folder, the one left is the parent's column as it was
        // listed; otherwise it's read when it's shown.
        let into = self.find.is_none() && self.dir.parent() == Some(old.as_path());
        self.parent_list =
            into.then(|| (old, left.into_iter().filter(|e| e.name != "..").collect()));
        self.sel = usize::from(self.entries.len() > 1 && self.entries[0].name == "..");
        self.top = 0;
        if let Some(n) = select {
            self.select_name(&n);
        }
        self.history = crate::history::record(&self.history, &self.dir);
    }

    /// `-`: the most recent other directory that still exists.
    fn go_back(&mut self) {
        let Some(prev) = self
            .history
            .iter()
            .find(|d| **d != self.dir && d.is_dir())
            .cloned()
        else {
            return self.error("No previous directory");
        };
        let here = self.dir.clone();
        self.chdir(prev, None);
        // Coming back to a directory selects the one just left, if inside it.
        if here.parent() == Some(self.dir.as_path()) {
            self.select_path(&here);
        }
    }

    /// Recent directories for the go-to prompt, as typed.
    fn recent(&self) -> Vec<String> {
        self.history
            .iter()
            .filter(|d| **d != self.dir)
            .take(50)
            .map(|d| crate::history::display(d))
            .collect()
    }

    // --------------------------------------------------------------- tags

    fn toggle_tag(&mut self) {
        let Some(e) = self.entries.get(self.sel) else {
            return;
        };
        if e.is_dir {
            return self.error("Only files can be tagged");
        }
        let p = e.path.clone();
        if let Some(i) = self.tags.iter().position(|t| *t == p) {
            self.tags.remove(i);
        } else {
            self.tags.push(p);
        }
        self.sel = (self.sel + 1).min(self.entries.len().saturating_sub(1));
        match self.tags.len() {
            0 => self.flash("No files tagged"),
            n => self.flash(format!("{n} tagged: Enter views them, Esc clears")),
        }
    }

    // --------------------------------------------------------------- find

    fn start_find(&mut self) {
        let saved = (std::mem::take(&mut self.entries), self.sel, self.top);
        let walk = Walk::start(&self.dir, self.show_hidden);
        self.find = Some(Find {
            walk,
            input: String::new(),
            total: 0,
            seen: 0,
            walking: true,
            saved,
        });
        self.sel = 0;
        self.top = 0;
        self.update_find(false);
    }

    /// Lists the paths matching the find input. `keep` keeps the same path
    /// selected (new results arrived); otherwise the first is selected.
    fn update_find(&mut self, keep: bool) {
        let Some(f) = &mut self.find else { return };
        // Whether the walk is done, before what it found: if it finishes in
        // between, the matches are all there, rather than missing the last
        // ones with the walk counted as done, never to be looked at again.
        let done = f.walk.done();
        let (hits, total) = f.walk.matching(&f.input, FIND_SHOWN);
        f.total = total;
        f.seen = f.walk.count();
        f.walking = !done;
        let root = f.walk.root.clone();
        let (colors, base) = (&self.colors, self.theme.text);
        let selected = self
            .entries
            .get(self.sel)
            .map(|e| e.path.clone())
            .filter(|_| keep);
        self.entries = hits
            .into_iter()
            .map(|rel| {
                let name = rel.trim_end_matches('/').to_string();
                let path = root.join(&name);
                let meta = fs::symlink_metadata(&path).ok();
                let is_link = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());
                let color = colors.as_ref().and_then(|c| c.path(&path, base));
                Entry::new(
                    name,
                    path,
                    rel.ends_with('/'),
                    is_link,
                    meta.as_ref(),
                    color,
                )
            })
            .collect();
        self.sel = selected
            .and_then(|p| self.entries.iter().position(|e| e.path == p))
            .unwrap_or(0);
        if !keep {
            self.top = 0;
        }
    }

    /// Leaves the find, back to the directory listing (`restore`) or not
    /// (a result was opened elsewhere).
    fn end_find(&mut self, restore: bool) {
        if let Some(f) = self.find.take()
            && restore
        {
            (self.entries, self.sel, self.top) = f.saved;
        }
    }

    /// Handles a key while finding; `None` lets the normal handling move
    /// the selection.
    fn find_key(&mut self, k: KeyEvent) -> Option<Action> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let f = self.find.as_mut()?;
        match k.code {
            KeyCode::Esc => self.end_find(true),
            KeyCode::Char('c') if ctrl => self.end_find(true),
            KeyCode::Enter => return Some(self.activate()),
            KeyCode::Backspace => {
                f.input.pop();
                self.update_find(false);
            }
            KeyCode::Char('u') if ctrl => {
                f.input.clear();
                self.update_find(false);
            }
            KeyCode::Char(c) if !ctrl => {
                f.input.push(c);
                self.update_find(false);
            }
            KeyCode::Left | KeyCode::Right => {}
            _ => return None,
        }
        Some(Action::None)
    }

    // --------------------------------------------------------------- help

    fn help_key(&mut self, k: KeyEvent) {
        let Some(scroll) = self.help else { return };
        self.help = crate::app::page_scroll(k.code, scroll, HELP.lines().count(), self.rows());
    }

    fn parent(&mut self) {
        if let Some(p) = self.dir.parent().map(Path::to_path_buf) {
            let here = self
                .dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            self.chdir(p, here);
        }
    }

    fn activate(&mut self) -> Action {
        let Some(e) = self.entries.get(self.sel) else {
            return Action::None;
        };
        if e.name == ".." {
            self.parent();
        } else if e.is_dir {
            let p = e.path.clone();
            self.end_find(false);
            self.chdir(p, None);
        } else {
            return Action::Open;
        }
        Action::None
    }

    /// Selects the first entry, starting at the selection (or just after it,
    /// for `next`) and wrapping around, whose name starts with the jump
    /// prefix, ignoring case. Returns false if nothing matches.
    fn jump_to(&mut self, next: bool) -> bool {
        let Some(prefix) = self.jump.as_ref().map(|p| p.to_lowercase()) else {
            return false;
        };
        let n = self.entries.len();
        let skip = usize::from(next);
        let found = (skip..n + skip).map(|d| (self.sel + d) % n).find(|&i| {
            self.entries[i].name != ".." && self.entries[i].name.to_lowercase().starts_with(&prefix)
        });
        if let Some(i) = found {
            self.sel = i;
        }
        found.is_some()
    }

    /// Handles a key while jumping; `None` means the jump ended and the key
    /// should be handled normally.
    fn jump_key(&mut self, k: KeyEvent) -> Option<Action> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let prefix = self.jump.as_mut()?;
        match k.code {
            KeyCode::Esc => self.jump = None,
            KeyCode::Backspace => {
                prefix.pop();
                self.jump_to(false);
            }
            KeyCode::Char('/') => {
                self.jump_to(true);
            }
            KeyCode::Char(c) if !ctrl => {
                prefix.push(c);
                self.jump_to(false);
            }
            _ => {
                self.jump = None;
                return None;
            }
        }
        Some(Action::None)
    }

    pub fn on_key(&mut self, k: KeyEvent) -> Action {
        self.message = None;
        let warned = self.edit_warned.take();
        if self.help.is_some() {
            self.help_key(k);
            return Action::None;
        }
        if self.goto.is_some() {
            self.goto_key(k);
            return Action::None;
        }
        if k.modifiers.contains(KeyModifiers::SHIFT)
            && self.scroll_preview(|app| app.scroll_preview(k.code))
        {
            return Action::None;
        }
        if let Some(action) = self.find_key(k) {
            return action;
        }
        if let Some(action) = self.jump_key(k) {
            return action;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let page = self.rows().saturating_sub(1).max(1);
        let last = self.entries.len().saturating_sub(1);
        let (_, cols) = self.grid();
        match k.code {
            KeyCode::Char('c') if ctrl => return Action::Quit,
            KeyCode::Char('r') if ctrl => self.refresh(),
            KeyCode::Esc if !self.tags.is_empty() => {
                self.tags.clear();
                self.flash("Tags cleared");
            }
            KeyCode::Esc => return Action::Quit,
            KeyCode::Up if self.sel >= cols => self.sel -= cols,
            KeyCode::Up => {}
            // Moving down from a full row into a shorter last row lands on its end.
            KeyCode::Down if self.sel / cols < last / cols => {
                self.sel = (self.sel + cols).min(last)
            }
            KeyCode::Down => {}
            KeyCode::PageUp => self.sel = self.sel.saturating_sub(page * cols),
            KeyCode::PageDown => self.sel = (self.sel + page * cols).min(last),
            KeyCode::Home => self.sel = 0,
            KeyCode::End => self.sel = last,
            // Across columns, Left and Right move between them; in one
            // column (a narrow window), they go up and open, as in the list.
            KeyCode::Left if cols > 1 => self.sel = self.sel.saturating_sub(1),
            KeyCode::Right if cols > 1 => self.sel = (self.sel + 1).min(last),
            KeyCode::Enter | KeyCode::Right => return self.activate(),
            KeyCode::Left | KeyCode::Backspace if self.find.is_none() => self.parent(),
            KeyCode::F(4) => {
                self.wide = !self.wide;
                if self.pane_area().is_some() {
                    let now = if self.wide {
                        "Names in columns"
                    } else {
                        "The list with sizes and dates"
                    };
                    self.flash(format!("{now} once the preview is off; beside it, a list"));
                }
            }
            KeyCode::F(2) => self.cycle_sort(),
            KeyCode::Char('r' | 'R') if !ctrl => self.reverse_sort(),
            KeyCode::F(3) => {
                self.show_hidden = !self.show_hidden;
                self.refresh();
            }
            KeyCode::F(5) => self.refresh(),
            KeyCode::F(6) | KeyCode::Char('p' | 'P') if !ctrl => self.toggle_preview(),
            KeyCode::Char('~') => {
                if let Some(home) = crate::paths::home() {
                    self.chdir(home, None);
                }
            }
            KeyCode::Char('#') => self.want_shell = Some(self.dir.clone()),
            KeyCode::Char('O') => self.open_external(),
            KeyCode::Char('/') if !ctrl => self.jump = Some(String::new()),
            KeyCode::Char('q' | 'Q') if !ctrl => return Action::Quit,
            KeyCode::Char('w' | 'W') if !ctrl => self.open_web(),
            KeyCode::Char('e' | 'E' | 'v' | 'V') if !ctrl => self.request_edit(warned),
            KeyCode::Char('j' | 'J') if !ctrl => {
                self.goto = Some(DirPrompt::new(&self.dir, self.show_hidden, self.recent()))
            }
            KeyCode::Char('-') => self.go_back(),
            KeyCode::Char(' ') => self.toggle_tag(),
            KeyCode::Char('f' | 'F') if !ctrl => self.start_find(),
            KeyCode::Char('y' | 'Y') if !ctrl => {
                if let Some(e) = self.entries.get(self.sel) {
                    let p = e.path.display().to_string();
                    self.flash(format!("Copied {p}"));
                    self.clipboard = Some(p);
                }
            }
            KeyCode::F(1) | KeyCode::Char('h' | 'H' | '?') => self.help = Some(0),
            KeyCode::Char('u' | 'U') if !ctrl => {
                if let Some(e) = self.entries.get(self.sel) {
                    self.usage = Some(Usage::start(&e.path));
                }
            }
            _ => {}
        }
        Action::None
    }

    /// Asks the caller to run the editor on the selected file, warning first
    /// (and needing a second press) if it doesn't look like text.
    fn request_edit(&mut self, warned: Option<PathBuf>) {
        let Some(e) = self.entries.get(self.sel) else {
            return;
        };
        if e.is_dir {
            return self.error(format!("{} is a directory; pick a file to edit", e.label()));
        }
        let path = e.path.clone();
        match crate::external::edit_check(&path, &e.label(), warned.as_deref(), 'E') {
            Ok(()) => self.want_edit = Some(path),
            Err((m, warning)) => {
                self.error(m);
                if warning {
                    self.edit_warned = Some(path);
                }
            }
        }
    }

    /// After the editor exits: rereads the directory, keeping the selection.
    pub fn edited(&mut self, path: &Path, result: io::Result<std::process::ExitStatus>) {
        self.refresh();
        self.select_path(path);
        if let Some(m) = crate::external::editor_error(&result) {
            self.error(m);
        }
    }

    /// After the shell exits: rereads the directory (it may have changed),
    /// keeping the selection.
    pub fn shell_done(&mut self, result: io::Result<std::process::ExitStatus>) {
        let selected = self.entries.get(self.sel).map(|e| e.path.clone());
        self.refresh();
        if let Some(p) = selected {
            self.select_path(&p);
        }
        if let Err(e) = result {
            self.error(format!(
                "Can't run shell \"{}\": {e} (set $SHELL)",
                crate::external::shell_program()
            ));
        }
    }

    /// Handles a key in the "go to directory" prompt.
    fn goto_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let Some(p) = &mut self.goto else { return };
        match k.code {
            KeyCode::Esc => self.goto = None,
            KeyCode::Char('c' | 'g') if ctrl => self.goto = None,
            KeyCode::Enter => {
                let empty = p.input.is_empty();
                let target = p.target();
                self.goto = None;
                if !empty {
                    self.go_to(target);
                }
            }
            KeyCode::Tab => p.complete(),
            KeyCode::BackTab | KeyCode::Up => p.step(-1),
            KeyCode::Down => p.step(1),
            KeyCode::Backspace => p.backspace(),
            KeyCode::Char('w') if ctrl => p.delete_word(),
            KeyCode::Char('u') if ctrl => p.clear(),
            KeyCode::Char(c) if !ctrl => p.push(c),
            _ => {}
        }
    }

    /// Shows a directory, or a file's directory with the file selected.
    fn go_to(&mut self, target: PathBuf) {
        let path = match crate::paths::canonicalize(&target) {
            Ok(p) => p,
            Err(e) => return self.error(format!("{}: {e}", target.display())),
        };
        if path.is_dir() {
            self.chdir(path, None);
        } else if let Some(dir) = path.parent() {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            self.chdir(dir.to_path_buf(), name);
        }
    }

    /// Stops showing (and counting) disk usage once another entry is selected.
    fn drop_stale_usage(&mut self) {
        let selected = self.entries.get(self.sel).map(|e| &e.path);
        if self
            .usage
            .as_ref()
            .is_some_and(|u| Some(&u.path) != selected)
        {
            self.usage = None;
        }
    }

    /// Called when idle; true if the screen needs redrawing for disk usage
    /// progress or its final total.
    pub fn tick(&mut self) -> bool {
        if self.poll_preview() {
            return true;
        }
        if let Some(crate::preview::Content::View(app)) = self.pane.as_mut().map(|p| &mut p.content)
            && app.tick_wave()
        {
            return true;
        }
        if let Some(f) = &self.find
            && f.walking
            && (f.walk.count() != f.seen || f.walk.done())
        {
            self.update_find(true);
            return true;
        }
        // Redraw while a count goes on, and once more when it's done.
        let mut changed = false;
        for u in [&mut self.usage, &mut self.pane_usage]
            .into_iter()
            .flatten()
        {
            if !u.reported {
                u.reported = u.totals().done;
                changed = true;
            }
        }
        changed
    }

    /// The size of the folder at `path`, for the preview's title: counted
    /// before, or counting now (started if it isn't).
    fn folder_size(&mut self, path: &Path) -> crate::usage::Totals {
        if let Some((_, t)) = self.sizes_kept.iter().find(|(p, _)| p == path) {
            return *t;
        }
        let u = match &self.pane_usage {
            Some(u) if u.path == path => u,
            _ => self.pane_usage.insert(Usage::start(path)),
        };
        let t = u.totals();
        if t.done {
            self.sizes_kept.push_front((path.to_path_buf(), t));
            self.sizes_kept.truncate(PREVIEWS_KEPT * 4);
        }
        t
    }

    /// The bottom-bar text for the disk usage count.
    fn usage_line(&self, u: &Usage) -> String {
        let t = u.totals();
        let mut s = format!(" {} on disk", human_size(t.disk));
        if t.dirs > 0 || t.files != 1 || !t.done {
            let files = if t.files == 1 { "file" } else { "files" };
            s += &format!(" ({} in {} {files}", human_size(t.bytes), t.files);
            if t.dirs > 0 {
                let dirs = if t.dirs == 1 {
                    "subdirectory"
                } else {
                    "subdirectories"
                };
                s += &format!(", {} {dirs}", t.dirs);
            }
            s += ")";
        } else {
            s += &format!(" ({} bytes)", t.bytes);
        }
        if t.errors > 0 {
            s += &format!(", {} unreadable", t.errors);
        }
        if !t.done {
            s += " …";
        }
        s
    }

    /// Opens the selected file or directory in the default web browser.
    fn open_web(&mut self) {
        let Some(e) = self.entries.get(self.sel) else {
            return;
        };
        self.message = Some(crate::external::open_message(&e.path, &e.label(), true));
    }

    /// Opens the selected file or directory in the OS's default application.
    fn open_external(&mut self) {
        let Some(e) = self.entries.get(self.sel) else {
            return;
        };
        self.message = Some(crate::external::open_message(&e.path, &e.label(), false));
    }

    /// Handles a mouse event; `None` means it was ignored.
    pub fn on_mouse(&mut self, m: MouseEvent) -> Option<Action> {
        let (colw, cols) = self.grid();
        let last = self.entries.len().saturating_sub(1);
        if let Some(scroll) = self.help {
            let max = HELP.lines().count().saturating_sub(self.rows());
            self.help = match m.kind {
                MouseEventKind::ScrollDown => Some((scroll + 3).min(max)),
                MouseEventKind::ScrollUp => Some(scroll.saturating_sub(3)),
                MouseEventKind::Down(_) => None,
                _ => return None,
            };
            return Some(Action::None);
        }
        if self.goto.is_some() && matches!(m.kind, MouseEventKind::Down(_)) {
            self.goto = None;
            return Some(Action::None);
        }
        let (list_x, list_w) = self.list_area();
        if m.column as usize >= list_x + list_w {
            // Over the pane: the wheel scrolls the preview.
            return self
                .scroll_preview(|app| app.wheel_preview(m.kind))
                .then_some(Action::None);
        }
        if (m.column as usize) < list_x {
            return self.parent_click(m);
        }
        match m.kind {
            MouseEventKind::ScrollDown => self.sel = (self.sel + 3 * cols).min(last),
            MouseEventKind::ScrollUp => self.sel = self.sel.saturating_sub(3 * cols),
            MouseEventKind::Down(MouseButton::Left) => {
                let row = m.row as usize;
                if row == 0 || row > self.rows() {
                    return None;
                }
                // The list's first column is a margin; each grid cell is `colw` wide.
                let col = if self.grid_shown() {
                    ((m.column as usize - list_x).saturating_sub(1) / colw).min(cols - 1)
                } else {
                    0
                };
                let i = (self.top + row - 1) * cols + col;
                if i >= self.entries.len() {
                    return None;
                }
                let double = self
                    .last_click
                    .is_some_and(|(j, t)| j == i && t.elapsed() < Duration::from_millis(400));
                self.sel = i;
                self.message = None;
                self.jump = None;
                if double {
                    self.last_click = None;
                    return Some(self.activate());
                }
                self.last_click = Some((i, Instant::now()));
            }
            MouseEventKind::Down(MouseButton::Right) => self.parent(),
            _ => return None,
        }
        self.message = None;
        self.jump = None;
        Some(Action::None)
    }

    /// A click in the parent folder's column: a folder opens, as in
    /// Finder, and a file is selected in the parent folder. The right
    /// button goes up, as anywhere.
    fn parent_click(&mut self, m: MouseEvent) -> Option<Action> {
        match m.kind {
            MouseEventKind::Down(MouseButton::Right) => self.parent(),
            MouseEventKind::Down(MouseButton::Left) => {
                let row = m.row as usize;
                let (entries, mark) = self.parent_view();
                if row == 0
                    || row > self.rows()
                    || Some(row - 1) == mark
                    || Some(m.column as usize) == self.parent_width()
                {
                    return None;
                }
                let e = entries.get(row - 1)?;
                let (path, name, is_dir) = (e.path.clone(), e.name.clone(), e.is_dir);
                if is_dir {
                    self.chdir(path, None);
                } else {
                    self.parent();
                    self.select_name(&name);
                }
            }
            _ => return None,
        }
        self.message = None;
        self.jump = None;
        Some(Action::None)
    }

    fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.refresh();
    }

    fn reverse_sort(&mut self) {
        self.reverse = !self.reverse;
        self.refresh();
    }

    pub fn draw(&mut self, out: &mut impl Write) -> io::Result<()> {
        self.drop_stale_usage();
        let rows = self.rows();
        let (colw, cols) = self.grid();
        // `top` is the first grid row shown (one entry per row in list view).
        let sel_row = self.sel / cols;
        if sel_row < self.top {
            self.top = sel_row;
        } else if sel_row >= self.top + rows {
            self.top = sel_row + 1 - rows;
        }
        queue!(out, terminal::BeginSynchronizedUpdate, cursor::Hide)?;
        if let Some(text) = self.clipboard.take() {
            queue!(out, crossterm::style::Print(crate::external::osc52(&text)))?;
        }

        // Status bar: directory on the left, counts and sort on the right.
        let dirs = self
            .entries
            .iter()
            .filter(|e| e.is_dir && e.name != "..")
            .count();
        let files = self.entries.iter().filter(|e| !e.is_dir).count();
        let bytes: u64 = self
            .entries
            .iter()
            .filter(|e| !e.is_dir)
            .filter_map(|e| e.size)
            .sum();
        let total = crate::compress::size(bytes);
        let tagged = if self.tags.is_empty() {
            String::new()
        } else {
            format!("{} tagged  ", self.tags.len())
        };
        let right = match &self.find {
            Some(f) => {
                let more = if f.total > self.entries.len() {
                    format!(" (first {})", self.entries.len())
                } else {
                    String::new()
                };
                let busy = if f.walking {
                    format!("  searching… {} paths", f.seen)
                } else {
                    String::new()
                };
                format!("{tagged}{} matches{more}{busy} ", f.total)
            }
            None => format!(
                "{tagged}{dirs} dirs  {files} files  {total}  Sort: {}{}{} ",
                self.sort.label(),
                if self.reverse { ", reversed" } else { "" },
                if self.show_hidden { "  +hidden" } else { "" }
            ),
        };
        let where_ = match &self.find {
            Some(_) => format!("Find under {}", self.dir.display()),
            None => self.dir.display().to_string(),
        };
        let left = format!(
            " {}",
            truncate_left(&where_, self.width.saturating_sub(right.width() + 2))
        );
        let mut p = Painter::new(self.width);
        let bold = crate::app::Style {
            bold: true,
            ..self.theme.status
        };
        p.text(bold, &left);
        p.text(
            bold,
            &" ".repeat(self.width.saturating_sub(left.width() + right.width())),
        );
        p.text(self.theme.status, &right);
        p.finish(out, 0, self.theme.status)?;

        if let Some(scroll) = self.help {
            let lines: Vec<&str> = HELP.lines().collect();
            crate::app::draw_page(out, &self.theme, self.width, &lines, scroll, self.rows())?;
        } else if self.grid_shown() {
            self.draw_grid(out, colw, cols)?;
        } else {
            self.draw_list(out)?;
        }
        if let Some(w) = self.parent_width() {
            self.load_parent();
            self.draw_parent(out, w)?;
        }
        if let Some((x, w)) = self.pane_area() {
            self.draw_pane(out, x, w)?;
        } else {
            self.pane = None;
            self.pane_usage = None;
            self.loader.cancel();
        }
        if let Some(g) = &self.goto {
            self.draw_suggestions(out, g)?;
        }
        self.draw_bottom(out)?;
        queue!(out, terminal::EndSynchronizedUpdate)?;
        out.flush()
    }

    fn entry_style(&self, i: usize, e: &Entry) -> crate::app::Style {
        match (i == self.sel, e.is_dir) {
            (true, _) => self.theme.select,
            _ if self.colors.is_some() => e.color.unwrap_or(self.theme.text),
            (false, true) => self.theme.dir,
            (false, false) => self.theme.text,
        }
    }

    /// Where a preview's contents go in the pane `w` columns wide from
    /// column `x`, beside a list of `rows` rows: under the title row, from
    /// a column in, under the title's name.
    fn content_area(x: usize, w: usize, rows: usize) -> (usize, usize, usize, usize) {
        (
            x + 1,
            2,
            w.saturating_sub(1).max(1),
            rows.saturating_sub(1).max(1),
        )
    }

    /// Whether a preview is being waited for, so the caller checks back soon.
    pub fn waiting(&self) -> bool {
        self.pane_area().is_some()
            && (self.loader.asked().is_some()
                || self.pane.as_ref().is_some_and(|p| p.content.filling()))
    }

    /// Takes the preview asked for once it's read. True if the pane
    /// changed: it arrived, or it's time to say it's loading.
    fn poll_preview(&mut self) -> bool {
        let Some((x, w)) = self.pane_area() else {
            return false;
        };
        let rows = self.rows();
        let area = Self::content_area(x, w, rows);
        if let Some((path, loaded)) = self.loader.poll(&self.listing(), (area.2, area.3)) {
            let selected = self.entries.get(self.sel).is_some_and(|e| e.path == path);
            if let (true, Some(opts)) = (selected, &self.opts) {
                let mut p = crate::preview::Preview::new(path, loaded, opts, area);
                p.stamp = self
                    .entries
                    .get(self.sel)
                    .map_or((None, None), Entry::stamp);
                self.pane = Some(p);
                return true;
            }
            return false;
        }
        let late = self
            .loader
            .waited()
            .is_some_and(|t| t >= crate::preview::SAY_LOADING);
        if late != self.said_loading {
            self.said_loading = late;
            return true;
        }
        false
    }

    /// The divider and the preview pane, `w` columns from column `x`: a
    /// title row with the name, then the selected entry's contents.
    fn draw_pane(&mut self, out: &mut impl Write, x: usize, w: usize) -> io::Result<()> {
        let rows = self.rows();
        for y in 1..=rows {
            // The divider, and the margin left of a preview's contents.
            let mut p = Painter::new_at(x - 1, 2);
            p.text(self.theme.gutter, "│");
            p.finish(out, y, self.theme.text)?;
        }
        let Some(e) = self.entries.get(self.sel) else {
            self.pane = None;
            for y in 1..=rows {
                Painter::new_at(x, w).finish(out, y, self.theme.text)?;
            }
            return Ok(());
        };
        let path = e.path.clone();
        // A folder's size is counted once its preview is shown; moving on
        // stops the count.
        let counts = e.is_dir && e.name != "..";
        if self.pane_usage.as_ref().is_some_and(|u| u.path != path) {
            self.pane_usage = None;
        }
        let area = Self::content_area(x, w, rows);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut title = Painter::new_at(x, w);
        title.text(
            Style {
                bold: true,
                ..self.theme.text
            },
            &format!(" {name}"),
        );
        let stamp = e.stamp();
        if !self.pane.as_ref().is_some_and(|p| p.path == path) {
            // Keep the one shown, and show this one if it's kept.
            // (a waveform isn't worth decoding unseen: it's read again).
            if let Some(old) = self.pane.take_if(|p| !p.content.filling()) {
                self.cache.push_front(old);
                self.cache.truncate(PREVIEWS_KEPT);
            }
            if let Some(i) = self
                .cache
                .iter()
                .position(|p| p.path == path && p.stamp == stamp)
            {
                self.pane = self.cache.remove(i);
                self.loader.cancel();
            }
        }
        if !self.pane.as_ref().is_some_and(|p| p.path == path) {
            // Not read yet: ask for it (the loader starts once the
            // selection settles) and show the name meanwhile.
            self.loader.request(&path);
            let waited = self.loader.waited().unwrap_or_default();
            let status = if self.loader.stuck() {
                "  busy: earlier previews are still being read"
            } else if waited >= crate::preview::SAY_LOADING {
                "  loading…"
            } else {
                ""
            };
            title.text(self.theme.hint, status);
            title.finish(out, 1, self.theme.text)?;
            for y in 2..=rows {
                Painter::new_at(x, w).finish(out, y, self.theme.text)?;
            }
            return Ok(());
        }
        let size = counts.then(|| self.folder_size(&path));
        let Some(pane) = &mut self.pane else {
            return Ok(());
        };
        if !pane.about.is_empty() {
            title.text(self.theme.gutter, &format!("  {}", pane.about));
        }
        if let Some(t) = size {
            let more = if t.done { "" } else { " …" };
            title.text(
                self.theme.gutter,
                &format!("  {}{more}", crate::compress::size(t.bytes)),
            );
        }
        if let Some(n) = &pane.note {
            title.text(self.theme.hint, &format!("  · {n}"));
        }
        title.finish(out, 1, self.theme.text)?;
        if rows < 2 {
            return Ok(());
        }
        match &mut pane.content {
            crate::preview::Content::View(app) => {
                app.place(area.0, area.1, area.2, area.3);
                app.draw_preview(out)?;
            }
            crate::preview::Content::Lines(lines) => {
                for y in 0..rows - 1 {
                    let mut p = Painter::new_at(x, w);
                    if let Some(l) = lines.get(y) {
                        let style = if l.ends_with('/') {
                            self.theme.dir
                        } else {
                            self.theme.text
                        };
                        p.text(style, &format!(" {l}"));
                    }
                    p.finish(out, y + 2, self.theme.text)?;
                }
            }
            crate::preview::Content::Dir(entries) => {
                draw_entries(
                    out,
                    &self.theme,
                    self.colors.is_some(),
                    (x, 2, w, rows - 1),
                    entries,
                    None,
                )?;
            }
            crate::preview::Content::Image(picture, table) => {
                let used = picture.rows.len() + 1;
                for y in 0..area.3 {
                    let mut p = Painter::new_at(area.0, area.2);
                    if let Some(row) = picture.rows.get(y) {
                        crate::picture::paint(&mut p, row, self.truecolor, self.theme.text.bg);
                    } else if table.is_some() && y >= used {
                        break;
                    }
                    p.finish(out, area.1 + y, self.theme.text)?;
                }
                if let Some(app) = table.as_mut().filter(|_| area.3 > used + 1) {
                    app.place(area.0, area.1 + used, area.2, area.3 - used);
                    app.draw_preview(out)?;
                }
            }
        }
        Ok(())
    }

    /// Reads the parent folder's entries for its column, unless they're
    /// already read.
    fn load_parent(&mut self) {
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else {
            return;
        };
        if self.parent_list.as_ref().is_none_or(|(p, _)| *p != parent) {
            // This folder is listed even if it's hidden and dotfiles aren't.
            let here = self
                .dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut listing = self.listing();
            let hidden_here = here.starts_with('.') && !listing.hidden;
            listing.hidden |= hidden_here;
            // A parent that can't be read shows empty.
            let mut entries = read_entries(&parent, &listing, usize::MAX)
                .map(|l| l.entries)
                .unwrap_or_default();
            if hidden_here {
                entries.retain(|e| !e.name.starts_with('.') || e.name == here);
            }
            self.parent_list = Some((parent, entries));
        }
    }

    /// The parent folder's column as shown: its entries from the first
    /// one shown, and which of those is this folder. This folder stays in
    /// view, near the middle once it's past the first screen.
    fn parent_view(&self) -> (&[Entry], Option<usize>) {
        let entries = match &self.parent_list {
            Some((p, e)) if Some(p.as_path()) == self.dir.parent() => e.as_slice(),
            _ => &[],
        };
        let here = self.dir.file_name().map(|n| n.to_string_lossy());
        let mark = entries
            .iter()
            .position(|e| Some(e.name.as_str()) == here.as_deref());
        let rows = self.rows();
        let top = mark.map_or(0, |i| {
            i.saturating_sub(rows / 2)
                .min(entries.len().saturating_sub(rows))
        });
        (&entries[top..], mark.map(|i| i - top))
    }

    /// The parent folder's column, `w` wide at the left, and its divider.
    fn draw_parent(&self, out: &mut impl Write, w: usize) -> io::Result<()> {
        let rows = self.rows();
        let (entries, mark) = self.parent_view();
        draw_entries(
            out,
            &self.theme,
            self.colors.is_some(),
            (0, 1, w, rows),
            entries,
            mark,
        )?;
        for y in 1..=rows {
            let mut p = Painter::new_at(w, 1);
            p.text(self.theme.gutter, "│");
            p.finish(out, y, self.theme.text)?;
        }
        Ok(())
    }

    fn draw_grid(&self, out: &mut impl Write, colw: usize, cols: usize) -> io::Result<()> {
        let cell = colw.saturating_sub(2).max(1);
        let (x, width) = self.list_area();
        for y in 0..self.rows() {
            let mut p = Painter::new_at(x, width);
            p.text(self.theme.text, " ");
            for c in 0..cols {
                let i = (self.top + y) * cols + c;
                let Some(e) = self.entries.get(i) else { break };
                let style = self.entry_style(i, e);
                let label = truncate_right(&e.label(), cell);
                if self.tags.contains(&e.path) {
                    p.text(self.theme.hit, "•");
                    p.text(style, &truncate_right(&label, cell.saturating_sub(1)));
                    p.text(
                        style,
                        &" ".repeat(
                            cell.saturating_sub(label.width().min(cell.saturating_sub(1)) + 1),
                        ),
                    );
                    p.text(self.theme.text, "  ");
                    continue;
                }
                p.text(style, &label);
                p.text(style, &" ".repeat(cell.saturating_sub(label.width())));
                p.text(self.theme.text, "  ");
            }
            p.finish(out, y + 1, self.theme.text)?;
        }
        Ok(())
    }

    fn draw_list(&self, out: &mut impl Write) -> io::Result<()> {
        let rows = self.rows();
        let (x, width) = self.list_area();
        let (sizes, dates, perms) = self.details(width);
        let meta_w = [(sizes, SIZE_W), (dates, DATE_W), (perms, PERMS_W)]
            .iter()
            .filter(|d| d.0)
            .map(|d| d.1)
            .sum::<usize>();
        let name_w = width.saturating_sub(meta_w + 2).max(4);
        let now = SystemTime::now();
        for y in 0..rows {
            let mut p = Painter::new_at(x, width);
            let i = self.top + y;
            let fill = if i == self.sel {
                self.theme.select
            } else {
                self.theme.text
            };
            if let Some(e) = self.entries.get(i) {
                let style = self.entry_style(i, e);
                let name = truncate_right(&e.label(), name_w);
                if self.tags.contains(&e.path) {
                    p.text(
                        Style {
                            bold: true,
                            ..self.theme.hit
                        },
                        "•",
                    );
                } else {
                    p.text(style, " ");
                }
                p.text(style, &name);
                p.text(style, &" ".repeat(name_w.saturating_sub(name.width())));
                // Folders have no size: their names end in a slash.
                let size = match e.size {
                    _ if e.is_dir => String::new(),
                    Some(n) => human_size(n),
                    None => "?".to_string(),
                };
                let meta_style = if i == self.sel {
                    self.theme.select
                } else {
                    self.theme.gutter
                };
                if sizes {
                    p.text(meta_style, &format!(" {size:>5}"));
                }
                if dates {
                    let date = e.modified.map(|t| short_time(t, now)).unwrap_or_default();
                    p.text(meta_style, &format!("  {date:<12}"));
                }
                if perms {
                    let mode = e.mode.map(crate::usage::perms).unwrap_or_default();
                    p.text(meta_style, &format!("  {mode:<9}"));
                }
            }
            p.finish(out, y + 1, fill)?;
        }
        Ok(())
    }

    /// Lists the prompt's suggestions just above the bottom bar, scrolled to
    /// keep the highlighted one in view.
    fn draw_suggestions(&self, out: &mut impl Write, g: &DirPrompt) -> io::Result<()> {
        let room = self.rows().min(10);
        if g.matches.is_empty() || room == 0 {
            return Ok(());
        }
        let shown = g.matches.len().min(room);
        let start = g.sel.map_or(0, |i| (i + 1).saturating_sub(shown));
        let more = g.matches.len() - shown;
        let first_y = self.height.saturating_sub(1 + shown);
        for (k, i) in (start..start + shown).enumerate() {
            let m = &g.matches[i];
            // Just the last component; the input shows the rest.
            // Recent directories in full; otherwise just the last
            // component, since the input shows the rest.
            let name = if g.showing_recent {
                m.trim_end_matches('/')
            } else {
                m.trim_end_matches('/').rsplit('/').next().unwrap_or(m)
            };
            let style = if g.sel == Some(i) {
                self.theme.select
            } else {
                self.theme.status
            };
            let mut p = Painter::new(self.width);
            p.text(style, &format!("  {name}/"));
            if k == 0 && start > 0 {
                p.text(self.theme.status, &format!("   ↑ {start} more"));
            }
            if k + 1 == shown && more > start {
                p.text(self.theme.status, &format!("   ↓ {} more", more - start));
            }
            p.finish(out, first_y + k, self.theme.status)?;
        }
        Ok(())
    }

    fn draw_bottom(&self, out: &mut impl Write) -> io::Result<()> {
        let y = self.height.saturating_sub(1);
        let mut p = Painter::new(self.width);
        if self.help.is_some() {
            p.text(
                self.theme.hint,
                " Up/Down/PgUp/PgDn scroll · any other key returns",
            );
            return p.finish(out, y, self.theme.text);
        }
        if let Some(f) = &self.find {
            let hint = match &self.message {
                Some((m, _)) => format!("   {m}"),
                None if f.input.is_empty() => {
                    "   words to look for in paths  ↑/↓ pick  Enter opens  Esc returns".into()
                }
                None if f.total == 0 && !f.walking => "   (no matches)".into(),
                None => String::new(),
            };
            return p.prompt(out, y, &self.theme, " Find: ", &f.input, &hint);
        }
        if let Some(g) = &self.goto {
            let hint = match (g.input.is_empty(), g.showing_recent) {
                (true, true) => "   ↑/↓ recent directories  Tab completes  Esc cancels",
                (true, false) => "   Tab completes  ~ home  Esc cancels",
                _ => "",
            };
            return p.prompt(out, y, &self.theme, " Go to directory: ", &g.input, hint);
        }
        match &self.message {
            Some((m, err)) => p.text(if *err { self.theme.error } else { self.theme.text }, m),
            None if let Some(prefix) = &self.jump => {
                let matched = self.entries.get(self.sel).is_some_and(|e| {
                    e.name != ".." && e.name.to_lowercase().starts_with(&prefix.to_lowercase())
                });
                p.text(self.theme.text, &format!(" Jump: {prefix}"));
                if !matched && !prefix.is_empty() {
                    p.text(self.theme.error, "  (no match)");
                }
                p.text(self.theme.hint, "   / Next  Enter View  Esc Cancel");
            }
            None if let Some(u) = &self.usage => p.text(self.theme.text, &self.usage_line(u)),
            None if self.hides_details() => {
                // Columns, or a narrow list, hide sizes, dates, permissions and
                // owners, so show them for the selection.
                let mut info = String::new();
                if let Some(e) = self.entries.get(self.sel) {
                    // A folder's name ends in a slash; it has no size to show.
                    let size = match e.size {
                        _ if e.is_dir => String::new(),
                        Some(n) => format!("{n} bytes  "),
                        None => "size unknown  ".to_string(),
                    };
                    let date = e.modified.map(format_time).unwrap_or_default();
                    let mode = e.mode.map(|m| format!("  {}", crate::usage::mode_string(m))).unwrap_or_default();
                    let owner = owner_text(e.owner);
                    let owner = if owner.is_empty() { owner } else { format!("  {owner}") };
                    info = format!(" {size}{date}{mode}{owner}");
                    p.text(self.theme.text, &info);
                }
                // The details come first; the key hints shrink to fit after them.
                let room = self.width.saturating_sub(info.width());
                let full = if self.grid_shown() { "   h Help  F4 Details  Q Quit" } else { "   h Help  Q Quit" };
                let hint = [full, "   h Help"].into_iter().find(|h| h.width() <= room);
                p.text(self.theme.hint, hint.unwrap_or(""));
            }
            None => p.text(
                self.theme.hint,
                " h Help  Enter View  / Jump  J Go to  F Find  - Back  Space Tag  E Edit  U Usage  Q Quit",
            ),
        }
        p.finish(out, y, self.theme.text)
    }
}

#[cfg(unix)]
fn unix_mode(meta: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(meta.permissions().mode())
}

#[cfg(not(unix))]
fn unix_mode(_: &fs::Metadata) -> Option<u32> {
    None
}

#[cfg(unix)]
fn unix_owner(meta: &fs::Metadata) -> Option<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.uid(), meta.gid()))
}

#[cfg(not(unix))]
fn unix_owner(_: &fs::Metadata) -> Option<(u32, u32)> {
    None
}

/// `owner:group` for the status line; empty where there's no such thing.
fn owner_text(owner: Option<(u32, u32)>) -> String {
    #[cfg(unix)]
    if let Some((uid, gid)) = owner {
        return crate::owners::owner_group(uid, gid);
    }
    let _ = owner;
    String::new()
}

pub(crate) fn human_size(n: u64) -> String {
    if n < 100_000 {
        return n.to_string();
    }
    let mut v = n as f64;
    for unit in ["K", "M", "G", "T", "P"] {
        v /= 1024.0;
        if v < 1000.0 {
            return if v < 10.0 {
                format!("{v:.1}{unit}")
            } else {
                format!("{v:.0}{unit}")
            };
        }
    }
    format!("{v:.0}E")
}

/// `t` as `ls -l` shows it, 12 wide: the time for the last six months,
/// else the year.
fn short_time(t: SystemTime, now: SystemTime) -> String {
    let local = chrono::DateTime::<chrono::Local>::from(t);
    let recent = now
        .duration_since(t)
        .is_ok_and(|d| d < Duration::from_secs(183 * 24 * 60 * 60));
    local
        .format(if recent { "%b %e %H:%M" } else { "%b %e  %Y" })
        .to_string()
}

fn format_time(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// Entries listed by name in the rectangle `(x, y, w, rows)`, as the
/// parent folder's column and a folder's preview show them; `mark` is the
/// one highlighted, if any.
fn draw_entries(
    out: &mut impl Write,
    theme: &Theme,
    colored: bool,
    (x, y, w, rows): (usize, usize, usize, usize),
    entries: &[Entry],
    mark: Option<usize>,
) -> io::Result<()> {
    for row in 0..rows {
        let mut p = Painter::new_at(x, w);
        let mut fill = theme.text;
        if let Some(e) = entries.get(row) {
            let style = match () {
                _ if mark == Some(row) => theme.trail,
                _ if colored => e.color.unwrap_or(theme.text),
                _ if e.is_dir => theme.dir,
                _ => theme.text,
            };
            if mark == Some(row) {
                fill = theme.trail;
            }
            p.text(
                style,
                &format!(
                    " {}",
                    truncate_right(&e.label(), w.saturating_sub(2).max(1))
                ),
            );
        }
        p.finish(out, y + row, fill)?;
    }
    Ok(())
}

fn truncate_right(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    out
}

/// The end of `s` that fits in `w` columns, after "…" if cut.
pub(crate) fn truncate_left(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut used = 1;
    let mut start = chars.len();
    while start > 0 {
        let cw = chars[start - 1].width().unwrap_or(0);
        if used + cw > w {
            break;
        }
        used += cw;
        start -= 1;
    }
    format!("…{}", chars[start..].iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512");
        assert_eq!(human_size(1_500_000), "1.4M");
        assert_eq!(human_size(50 * 1024 * 1024), "50M");
    }

    #[test]
    fn dates_show_the_time_for_six_months_then_the_year() {
        let now = SystemTime::now();
        let day = Duration::from_secs(24 * 60 * 60);
        let recent = short_time(now - 30 * day, now);
        let old = short_time(now - 400 * day, now);
        let ahead = short_time(now + 2 * day, now);
        assert!(
            recent.contains(':') && recent.chars().count() == 12,
            "{recent}"
        );
        for d in [&old, &ahead] {
            assert!(
                !d.contains(':') && d.chars().count() == 12 && d[8..].parse::<u32>().is_ok(),
                "{d}"
            );
        }
    }

    #[test]
    fn truncation() {
        assert_eq!(truncate_right("abcdef", 4), "abc…");
        assert_eq!(truncate_left("/a/b/c/d", 5), "…/c/d");
        assert_eq!(truncate_left("/a", 5), "/a");
    }

    #[test]
    fn more_sizes_and_wide_truncation() {
        assert_eq!(human_size(99_999), "99999");
        assert_eq!(human_size(100_000), "98K");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5.0G");
        assert_eq!(truncate_right("漢字漢字", 5), "漢字…");
        assert_eq!(truncate_left("漢字漢字", 5), "…漢字");
    }

    /// A scratch directory with a subdirectory and a few files of known sizes.
    fn fixture(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lyst-browser-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("Zeta")).unwrap();
        fs::write(d.join("c.rs"), vec![b'x'; 300]).unwrap();
        fs::write(d.join("A.md"), "1").unwrap();
        fs::write(d.join("b.txt"), vec![b'x'; 10]).unwrap();
        fs::write(d.join(".hidden"), "").unwrap();
        d
    }

    fn labels(b: &Browser) -> Vec<String> {
        b.entries.iter().map(Entry::label).collect()
    }

    #[test]
    fn sorting_and_hidden_files() {
        let dir = fixture("sort");
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        assert_eq!(labels(&b), ["..", "Zeta/", "A.md", "b.txt", "c.rs"]);
        assert_eq!(b.sel, 1, "starts on the first real entry, not ..");

        let order = |b: &mut Browser, sort| {
            b.sort = sort;
            b.refresh();
            labels(b)
        };
        assert_eq!(
            order(&mut b, Sort::Ext),
            ["..", "Zeta/", "A.md", "c.rs", "b.txt"]
        );
        assert_eq!(
            order(&mut b, Sort::Size),
            ["..", "Zeta/", "c.rs", "b.txt", "A.md"]
        );

        b.sort = Sort::Name;
        b.show_hidden = true;
        b.refresh();
        assert_eq!(
            labels(&b),
            ["..", "Zeta/", ".hidden", "A.md", "b.txt", "c.rs"]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reverse_sort_keeps_directories_first() {
        let dir = fixture("reverse");
        fs::create_dir_all(dir.join("alpha")).unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        assert_eq!(
            labels(&b),
            ["..", "alpha/", "Zeta/", "A.md", "b.txt", "c.rs"]
        );

        b.on_key(key('R'));
        assert!(b.prefs().reverse());
        assert_eq!(
            labels(&b),
            ["..", "Zeta/", "alpha/", "c.rs", "b.txt", "A.md"]
        );

        let order = |b: &mut Browser, sort| {
            b.sort = sort;
            b.refresh();
            labels(b)
        };
        // Smallest first; extensions Z to A.
        assert_eq!(
            order(&mut b, Sort::Size),
            ["..", "Zeta/", "alpha/", "A.md", "b.txt", "c.rs"]
        );
        assert_eq!(
            order(&mut b, Sort::Ext),
            ["..", "Zeta/", "alpha/", "b.txt", "c.rs", "A.md"]
        );

        // Lower case r toggles back.
        b.on_key(key('r'));
        assert!(!b.prefs().reverse());
        assert_eq!(
            labels(&b),
            ["..", "alpha/", "Zeta/", "A.md", "c.rs", "b.txt"]
        );

        // The setting carries over when the browser is reopened.
        let b = Browser::new(
            &dir,
            false,
            Prefs::new(false).sorted(Sort::Size).reversed(true),
        )
        .unwrap();
        assert_eq!(
            labels(&b),
            ["..", "Zeta/", "alpha/", "A.md", "b.txt", "c.rs"]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sort_cycles_through_all_modes() {
        let mut s = Sort::Name;
        let mut seen = vec![];
        for _ in 0..4 {
            seen.push(s.label());
            s = s.next();
        }
        assert!(s == Sort::Name);
        assert_eq!(seen, ["name", "extension", "size", "date"]);
    }

    #[test]
    fn refresh_keeps_selection_and_file_list_skips_dirs() {
        let dir = fixture("refresh");
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        b.select_name("b.txt");
        fs::write(dir.join("a0.txt"), "").unwrap();
        b.refresh();
        assert_eq!(b.entries[b.sel].name, "b.txt");

        let (files, idx) = b.file_list();
        let names: Vec<_> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["A.md", "a0.txt", "b.txt", "c.rs"]);
        assert_eq!(idx, 2);

        b.select_path(&b.dir.join("c.rs"));
        assert_eq!(b.entries[b.sel].name, "c.rs");
        // A path in another directory is ignored.
        b.select_path(Path::new("/elsewhere/A.md"));
        assert_eq!(b.entries[b.sel].name, "c.rs");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn slash_jumps_by_prefix_and_cycles() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-jump-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in ["bar", "baz", "Bob", "cat"] {
            fs::write(dir.join(n), "").unwrap();
        }
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        let sel = |b: &Browser| b.entries[b.sel].name.clone();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let code = |c| KeyEvent::new(c, KeyModifiers::NONE);
        let start = sel(&b);

        // Letters without `/` don't move the selection.
        b.on_key(key('c'));
        assert_eq!(sel(&b), start);
        assert!(b.jump.is_none());

        b.on_key(key('/'));
        b.on_key(key('c'));
        assert_eq!(sel(&b), "cat");
        // Backspace widens the prefix; matching ignores case.
        b.on_key(code(KeyCode::Backspace));
        b.on_key(key('B'));
        assert_eq!(sel(&b), "bar", "wraps around to the first match");
        b.on_key(key('a'));
        b.on_key(key('z'));
        assert_eq!(sel(&b), "baz");
        // `/` again moves to the next match of the prefix.
        b.on_key(code(KeyCode::Backspace));
        b.on_key(code(KeyCode::Backspace));
        b.on_key(key('/'));
        assert_eq!(sel(&b), "Bob");
        b.on_key(key('/'));
        assert_eq!(sel(&b), "bar", "wraps around");
        // No match leaves the selection where it was.
        b.on_key(key('q'));
        assert_eq!(sel(&b), "bar");
        // Esc ends the jump; the selection stays.
        b.on_key(code(KeyCode::Esc));
        assert!(b.jump.is_none());
        assert_eq!(sel(&b), "bar");
        // An arrow ends the jump and moves as usual.
        b.on_key(key('/'));
        b.on_key(code(KeyCode::Down));
        assert!(b.jump.is_none());
        assert_eq!(sel(&b), "baz");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn j_goes_to_a_typed_directory() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-goto-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("alpha/beta")).unwrap();
        fs::write(dir.join("alpha/beta/file.txt"), "").unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        b.resize(80, 12);
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let code = |c| KeyEvent::new(c, KeyModifiers::NONE);

        b.on_key(key('j'));
        for c in "al".chars() {
            b.on_key(key(c));
        }
        b.on_key(code(KeyCode::Tab));
        b.on_key(code(KeyCode::Tab));
        assert_eq!(b.goto.as_ref().unwrap().input, "alpha/beta/");
        let mut screen = Vec::new();
        b.draw(&mut screen).unwrap();
        let screen = String::from_utf8_lossy(&screen);
        assert!(
            screen.contains("Go to directory: ") && screen.contains("alpha/beta/"),
            "{screen}"
        );
        b.on_key(code(KeyCode::Enter));
        assert!(b.goto.is_none());
        assert_eq!(
            b.dir,
            crate::paths::canonicalize(&dir.join("alpha/beta")).unwrap()
        );

        // A file goes to its directory with the file selected; `q` is typed.
        b.on_key(key('j'));
        for c in "../../alpha/beta/file.txt".chars() {
            b.on_key(key(c));
        }
        b.on_key(code(KeyCode::Enter));
        assert_eq!(b.entries[b.sel].name, "file.txt");

        // Missing paths are an error; Esc cancels without moving.
        let here = b.dir.clone();
        b.on_key(key('j'));
        b.on_key(key('q'));
        b.on_key(code(KeyCode::Enter));
        assert!(b.message.as_ref().is_some_and(|(_, err)| *err));
        b.on_key(key('j'));
        b.on_key(key('x'));
        b.on_key(code(KeyCode::Esc));
        assert!(b.goto.is_none());
        assert_eq!(b.dir, here);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn e_edits_files_and_warns_about_binary_ones() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-edit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("adir")).unwrap();
        fs::write(dir.join("b.bin"), b"\0\x01\x02").unwrap();
        fs::write(dir.join("c.txt"), "text\n").unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);

        assert_eq!(b.entries[b.sel].name, "adir");
        b.on_key(key('e'));
        assert!(b.want_edit.is_none());
        assert!(
            b.message
                .as_ref()
                .is_some_and(|(m, err)| *err && m.contains("directory"))
        );

        b.on_key(down);
        b.on_key(key('e'));
        assert!(b.want_edit.is_none(), "warned first");
        assert!(
            b.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("doesn't look like a text file"))
        );
        b.on_key(key('E'));
        assert_eq!(b.want_edit.take(), Some(b.entries[b.sel].path.clone()));

        b.on_key(down);
        b.on_key(key('v'));
        let path = b.want_edit.take().unwrap();
        assert!(path.ends_with("c.txt"));
        b.edited(&path, Ok(std::process::ExitStatus::default()));
        assert_eq!(b.entries[b.sel].name, "c.txt");
        assert!(b.message.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    fn press(b: &mut Browser, s: &str) {
        for c in s.chars() {
            b.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
    }

    fn code(b: &mut Browser, c: KeyCode) -> Action {
        b.on_key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    #[test]
    fn f_finds_files_below_and_esc_returns() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-find-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("a/b/notes.md"), "x").unwrap();
        fs::write(dir.join("a/other.md"), "x").unwrap();
        fs::write(dir.join("top.txt"), "x").unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        let before = labels(&b);

        press(&mut b, "f");
        let deadline = Instant::now() + Duration::from_secs(10);
        while b.find.as_ref().unwrap().walking {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
            b.tick();
        }
        assert_eq!(
            b.entries.len(),
            5,
            "everything, while nothing is typed: {:?}",
            labels(&b)
        );
        press(&mut b, "B NOTE");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(labels(&b), [format!("a{sep}b{sep}notes.md")]);
        // Enter opens it; the results stay for when the viewer closes.
        assert!(matches!(code(&mut b, KeyCode::Enter), Action::Open));
        let (files, idx) = b.file_list();
        assert_eq!(
            files[idx],
            crate::paths::canonicalize(&dir.join("a/b/notes.md")).unwrap()
        );
        b.refresh();
        assert_eq!(b.entries.len(), 1);

        // Esc goes back to the listing as it was.
        code(&mut b, KeyCode::Esc);
        assert!(b.find.is_none());
        assert_eq!(labels(&b), before);

        // Entering a found directory leaves the find there.
        press(&mut b, "f");
        while b.find.as_ref().unwrap().walking {
            std::thread::sleep(Duration::from_millis(5));
            b.tick();
        }
        press(&mut b, "a");
        b.sel = b.entries.iter().position(|e| e.name == "a").unwrap();
        code(&mut b, KeyCode::Enter);
        assert!(b.find.is_none());
        assert!(b.dir.ends_with("a"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn space_tags_files_to_view_together() {
        let dir = fixture("tags");
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        let names = |b: &Browser, v: &[PathBuf]| -> Vec<String> {
            let _ = b;
            v.iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        // Directories can't be tagged.
        b.sel = b
            .entries
            .iter()
            .position(|e| e.is_dir && e.name != "..")
            .unwrap();
        press(&mut b, " ");
        assert!(b.tags.is_empty() && b.message.as_ref().is_some_and(|(_, e)| *e));
        let files: Vec<usize> = (0..b.entries.len())
            .filter(|&i| !b.entries[i].is_dir)
            .collect();
        b.sel = files[2];
        press(&mut b, " ");
        b.sel = files[0];
        press(&mut b, " ");
        assert_eq!(b.sel, files[0] + 1, "moves down after tagging");
        let (list, idx) = b.file_list();
        assert_eq!(list.len(), 2);
        assert_eq!(
            names(&b, &list),
            [
                b.entries[files[2]].name.clone(),
                b.entries[files[0]].name.clone()
            ]
        );
        assert_eq!(
            idx, 0,
            "the selection isn't tagged: start at the first tagged file"
        );
        b.sel = files[0];
        assert_eq!(b.file_list().1, 1);
        // Untag, then Esc clears the rest before it quits.
        press(&mut b, " ");
        assert_eq!(b.tags.len(), 1);
        assert!(matches!(code(&mut b, KeyCode::Esc), Action::None));
        assert!(b.tags.is_empty());
        assert!(matches!(code(&mut b, KeyCode::Esc), Action::Quit));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn minus_goes_back_and_j_lists_recent_directories() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-back-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("one/two")).unwrap();
        let dir = crate::paths::canonicalize(&dir).unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        press(&mut b, "-");
        assert!(
            b.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("No previous"))
        );
        b.chdir(dir.join("one/two"), None);
        press(&mut b, "-");
        assert_eq!(b.dir, dir);
        press(&mut b, "-");
        assert_eq!(b.dir, dir.join("one/two"), "again returns");
        // The empty prompt offers the other directories, most recent first.
        press(&mut b, "j");
        let g = b.goto.as_ref().unwrap();
        assert!(g.showing_recent);
        assert_eq!(g.matches[0], crate::history::display(&dir));
        code(&mut b, KeyCode::Down);
        code(&mut b, KeyCode::Enter);
        assert_eq!(b.dir, dir);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The screen as plain text, escape sequences removed.
    /// The browser's frame on its `w` × `h` screen, once the preview, if
    /// any, has been read.
    fn frame(b: &mut Browser, w: u16, h: u16) -> vt100::Parser {
        b.resize(w, h);
        let mut out = Vec::new();
        // Draw until the preview is read and a folder's size counted (each
        // starts with a frame).
        // The frame kept is one drawn after a draw that left nothing to
        // finish, and that left nothing itself: a small count can start and
        // end within one draw, or end between a draw and the check after it.
        let give_up = Instant::now() + Duration::from_secs(5);
        let busy =
            |b: &Browser| b.waiting() || b.pane_usage.as_ref().is_some_and(|u| !u.totals().done);
        let mut settled = false;
        loop {
            out.clear();
            b.draw(&mut out).unwrap();
            let quiet = !busy(b);
            if (settled && quiet) || Instant::now() >= give_up {
                break;
            }
            settled = quiet;
            while busy(b) && Instant::now() < give_up {
                std::thread::sleep(Duration::from_millis(5));
                b.tick();
            }
        }
        crate::app::render(&out, w, h)
    }

    /// The preview pane's first column, as last laid out.
    fn pane_x(b: &Browser) -> u16 {
        b.pane_area().expect("the pane is shown").0 as u16
    }

    #[test]
    fn the_preview_scrolls_is_kept_and_hands_over_to_the_viewer() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!(
            "lyst-browser-preview-scroll-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lines: String = (1..=100).map(|i| format!("{i}\n")).collect();
        fs::write(dir.join("a.txt"), &lines).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(lines.as_bytes()).unwrap();
        fs::write(dir.join("b.txt.gz"), gz.finish().unwrap()).unwrap();
        // The listing holds canonical paths (on macOS /var is /private/var).
        let dir = crate::paths::canonicalize(&dir).unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        let top = |b: &mut Browser| {
            let f = frame(b, 120, 12);
            let x = pane_x(b) + 1;
            f.screen()
                .contents_between(2, x, 2, x + 4)
                .trim_end()
                .to_string()
        };
        assert_eq!(b.entries[b.sel].name, "a.txt");
        assert_eq!(top(&mut b), "1");

        // Shift + keys scroll it; plain keys still move the selection.
        let shift = |c| KeyEvent::new(c, KeyModifiers::SHIFT);
        b.on_key(shift(KeyCode::Down));
        assert_eq!(top(&mut b), "2");
        b.on_key(shift(KeyCode::PageDown));
        assert_eq!(top(&mut b), "10");
        b.on_key(shift(KeyCode::End));
        assert_eq!(top(&mut b), "92");
        b.on_key(shift(KeyCode::Home));
        assert_eq!(top(&mut b), "1");

        // The wheel over the pane scrolls it; over the list it moves the selection.
        let wheel = |kind, column| MouseEvent {
            kind,
            column,
            row: 3,
            modifiers: KeyModifiers::NONE,
        };
        assert!(b.on_mouse(wheel(MouseEventKind::ScrollDown, 90)).is_some());
        assert_eq!(top(&mut b), "4");
        assert_eq!(b.entries[b.sel].name, "a.txt");

        // Enter takes the line it's scrolled to; a plain file is read again.
        let (doc, line) = b.take_preview(&dir.join("a.txt"));
        assert!(doc.is_none());
        assert_eq!(line, Some(4));
        assert!(b.pane.is_none());

        // A decompressed file, all there, is handed over as it is.
        b.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(top(&mut b), "1");
        let (doc, line) = b.take_preview(&dir.join("b.txt.gz"));
        assert_eq!(doc.map(|d| d.line_count()), Some(100));
        assert_eq!(line, Some(1));
        assert!(b.take_preview(&dir.join("b.txt.gz")).0.is_none());

        // Going back to a file shown before shows it at once, as it was left.
        assert_eq!(top(&mut b), "1");
        b.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(top(&mut b), "1");
        b.on_key(shift(KeyCode::Down));
        b.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(top(&mut b), "1");
        b.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        let mut out = Vec::new();
        b.draw(&mut out).unwrap();
        assert!(!b.waiting());
        let x = pane_x(&b) + 1;
        assert_eq!(
            crate::app::render(&out, 120, 12)
                .screen()
                .contents_between(2, x, 2, x + 4)
                .trim_end(),
            "2"
        );
        // F5 forgets them.
        b.refresh();
        assert!(b.cache.is_empty() && b.pane.is_none());
    }

    #[test]
    fn sounds_preview_as_their_waveform_over_their_metadata() {
        let dir =
            std::env::temp_dir().join(format!("lyst-browser-preview-wave-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/tone.mp3"),
            dir.join("tone.mp3"),
        )
        .unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        let f = frame(&mut b, 120, 24);
        let x = pane_x(&b) + 1;
        // 21 rows: 7 of waveform (a quiet tone, so only the middle one is
        // filled), a blank row, then the table.
        assert!(
            f.screen()
                .contents_between(5, x, 5, 120)
                .trim()
                .chars()
                .all(|c| c == '▀')
        );
        assert!(f.screen().contents_between(5, x, 5, 120).contains('▀'));
        assert!(
            f.screen()
                .contents_between(10, x, 10, 120)
                .starts_with("Section"),
            "{}",
            f.screen().contents()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn images_are_drawn_in_color_with_half_blocks() {
        let dir =
            std::env::temp_dir().join(format!("lyst-browser-preview-image-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/photo.jpg"),
            dir.join("photo.jpg"),
        )
        .unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        b.truecolor = true;
        let f = frame(&mut b, 120, 24);
        let s = f.screen();
        let x = pane_x(&b) + 1;
        let cell = s.cell(2, x).unwrap();
        assert_eq!(cell.contents(), "▀");
        assert!(
            matches!(cell.fgcolor(), vt100::Color::Rgb(..))
                && matches!(cell.bgcolor(), vt100::Color::Rgb(..))
        );
        // 14 rows of picture (two thirds of 21), a blank row, then the table.
        assert_eq!(s.contents_between(15, x, 15, x + 1), "▀");
        assert!(s.contents_between(16, x - 1, 16, 120).trim().is_empty());
        assert!(s.contents_between(17, x, 17, 120).starts_with("Section"));

        // Without 24-bit color, the 256-color palette.
        b.truecolor = false;
        b.forget_previews();
        let f = frame(&mut b, 120, 24);
        assert!(matches!(
            f.screen().cell(2, x).unwrap().fgcolor(),
            vt100::Color::Idx(16..=255)
        ));
    }

    #[test]
    fn the_pane_shows_the_name_while_the_preview_is_read() {
        let dir = fixture("preview-wait");
        let mut b = Browser::new(&dir, false, Prefs::new(false).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        b.resize(120, 12);
        let mut out = Vec::new();
        b.draw(&mut out).unwrap();
        // Asked for, not read yet: the name, nothing else.
        assert!(b.waiting());
        let s = crate::app::render(&out, 120, 12);
        let x = pane_x(&b);
        assert_eq!(
            s.screen().contents_between(1, x, 1, 120).trim_end(),
            " Zeta"
        );
        // Once read, it shows.
        let s = frame(&mut b, 120, 12);
        assert!(!b.waiting());
        assert_eq!(
            s.screen().contents_between(1, x, 1, 120).trim_end(),
            " Zeta  0 entries  0 bytes"
        );
        // F5 rereads it.
        b.refresh();
        assert!(b.pane.is_none());
        assert_eq!(
            frame(&mut b, 120, 12)
                .screen()
                .contents_between(1, x, 1, 120)
                .trim_end(),
            " Zeta  0 entries  0 bytes"
        );
    }

    #[test]
    fn p_shows_the_selected_file_beside_the_list() {
        let dir = fixture("preview");
        let long = format!("{}.txt", "n".repeat(90));
        fs::write(dir.join(&long), "").unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        b.set_options(crate::app::test_options());
        assert!(!frame(&mut b, 98, 12).screen().contents().contains('│'));

        press(&mut b, "P");
        assert!(b.prefs().preview);
        // Two panes, below the width for three columns: the list takes
        // half; the pane starts after the divider.
        let f = frame(&mut b, 98, 12);
        let s = f.screen();
        for row in 1..=10 {
            assert_eq!(s.contents_between(row, 49, row, 50), "│", "row {row}");
        }
        assert_eq!(
            s.contents_between(1, 50, 1, 98).trim_end(),
            " Zeta  0 entries  0 bytes"
        );
        // The long name is cut off at the divider.
        let row = (0..12)
            .find(|&r| s.contents_between(r, 0, r, 10).contains("nnnn"))
            .unwrap();
        assert!(s.contents_between(row, 0, row, 49).contains('…'));

        // It follows the selection.
        b.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let f = frame(&mut b, 98, 12);
        assert!(
            f.screen()
                .contents_between(1, 50, 1, 98)
                .starts_with(" A.md  ")
        );
        assert_eq!(f.screen().contents_between(2, 51, 2, 52), "1");

        // A click on the pane doesn't select anything; one on the list does.
        let click = |column, row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        assert!(b.on_mouse(click(70, 2)).is_none());
        assert_eq!(b.entries[b.sel].name, "A.md");
        assert!(b.on_mouse(click(10, 2)).is_some());
        assert_eq!(b.entries[b.sel].name, "Zeta");

        // The help page takes the whole window; F6 turns the pane off too.
        b.on_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
        assert!(!frame(&mut b, 98, 12).screen().contents().contains('│'));
        b.help = None;
        b.on_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE));
        assert!(!b.prefs().preview);
        assert!(!frame(&mut b, 98, 12).screen().contents().contains('│'));
    }

    #[test]
    fn the_preview_waits_for_a_wide_enough_window() {
        let dir = fixture("preview-narrow");
        let mut b = Browser::new(&dir, false, Prefs::new(true).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        // Beside the pane, the wide view is a list of names, as wide as they
        // need, but at least 20.
        let f = frame(&mut b, 98, 10);
        assert_eq!(f.screen().contents_between(1, 20, 1, 21), "│");
        assert_eq!(f.screen().contents_between(1, 0, 1, 20).trim_end(), " ..");
        assert_eq!(
            f.screen().contents_between(2, 0, 2, 20).trim_end(),
            " Zeta/"
        );
        assert!(!frame(&mut b, 89, 10).screen().contents().contains('│'));

        // Turning it on in a narrow window says why it doesn't show.
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        b.set_options(crate::app::test_options());
        b.resize(80, 10);
        press(&mut b, "p");
        let f = frame(&mut b, 80, 10);
        assert!(
            f.screen()
                .contents_between(9, 0, 9, 80)
                .contains("at least 90 columns")
        );
        assert!(frame(&mut b, 90, 10).screen().contents().contains('│'));
    }

    fn screen(b: &mut Browser) -> String {
        let mut out = Vec::new();
        b.draw(&mut out).unwrap();
        let raw = String::from_utf8_lossy(&out);
        let re = regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap();
        re.replace_all(&raw, "").into_owned()
    }

    #[test]
    fn header_totals_file_sizes_and_unix_shows_permissions() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-perms-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), vec![b'x'; 600]).unwrap();
        fs::write(dir.join("b.txt"), vec![b'y'; 400]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.join("a.txt"), fs::Permissions::from_mode(0o640)).unwrap();
        }
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        b.resize(80, 8);
        let s = screen(&mut b);
        assert!(s.contains("1 dirs  2 files  1000 bytes"), "{s}");
        #[cfg(unix)]
        assert!(s.contains("rw-r-----"), "{s}");
        #[cfg(not(unix))]
        assert!(!s.contains("rw-"), "{s}");
        // Narrower lists leave out permissions, then dates, keeping room for
        // the names (here at most 5 wide); then the bottom line has them.
        let row = |b: &mut Browser, w| {
            let f = frame(b, w, 8);
            let s = f.screen();
            let r = (1..7)
                .find(|&r| s.contents_between(r, 0, r, w).contains("a.txt"))
                .unwrap();
            (
                s.contents_between(r, 0, r, w),
                s.contents_between(7, 0, 7, w),
            )
        };
        let (line, _) = row(&mut b, 38);
        assert!(cfg!(not(unix)) || line.contains("rw-r-----"), "{line}");
        let (line, bottom) = row(&mut b, 36);
        assert!(
            !line.contains("rw-") && line.contains(":") && bottom.contains("Help"),
            "{line}"
        );
        b.select_name("a.txt");
        let (line, bottom) = row(&mut b, 26);
        assert!(
            line.trim_end().ends_with(" 600") && !line.contains(':'),
            "{line}"
        );
        assert!(bottom.starts_with(" 600 bytes  "), "{bottom}");
        b.select_name("sub");

        // The wide view puts it on the bottom line for the selection.
        b.resize(80, 8);
        b.wide = true;
        b.select_name("a.txt");
        let s = screen(&mut b);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = fs::metadata(dir.join("a.txt")).unwrap();
            let owner = crate::owners::owner_group(m.uid(), m.gid());
            assert!(
                s.contains(&format!(
                    " 600 bytes  {}",
                    format_time(m.modified().unwrap())
                )) && s.contains(&format!("rw-r----- (640)  {owner}")),
                "{s}"
            );
        }
        #[cfg(not(unix))]
        assert!(s.contains(" 600 bytes  ") && !s.contains("(640)"), "{s}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_asks_for_a_shell_here() {
        let mut b = Browser::new(Path::new("samples"), false, Prefs::new(false)).unwrap();
        press(&mut b, "#");
        assert_eq!(b.want_shell.take(), Some(b.dir.clone()));
        b.shell_done(Ok(std::process::ExitStatus::default()));
        assert!(b.message.is_none());
    }

    #[test]
    fn h_shows_help_and_y_copies_the_path() {
        let mut b = Browser::new(Path::new("samples"), false, Prefs::new(false)).unwrap();
        b.resize(80, 20);
        press(&mut b, "h");
        let mut out = Vec::new();
        b.draw(&mut out).unwrap();
        assert!(String::from_utf8_lossy(&out).contains("lyst file browser"));
        // The wheel scrolls it (not past the end); a click closes it.
        let mouse = |kind| MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        b.resize(80, 10);
        b.on_mouse(mouse(MouseEventKind::ScrollDown));
        assert_eq!(b.help, Some(3));
        for _ in 0..50 {
            b.on_mouse(mouse(MouseEventKind::ScrollDown));
        }
        assert_eq!(b.help, Some(HELP.lines().count() - 8));
        b.on_mouse(mouse(MouseEventKind::ScrollUp));
        assert_eq!(b.help, Some(HELP.lines().count() - 11));
        b.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left)));
        assert!(b.help.is_none());
        b.resize(80, 20);
        press(&mut b, "h");
        press(&mut b, "x");
        assert!(b.help.is_none(), "any other key closes it");
        press(&mut b, "y");
        let path = b.entries[b.sel].path.display().to_string();
        let mut out = Vec::new();
        b.draw(&mut out).unwrap();
        assert!(String::from_utf8_lossy(&out).contains(&crate::external::osc52(&path)));
    }

    #[test]
    fn q_quits_unless_jumping() {
        let mut b = Browser::new(Path::new("samples"), false, Prefs::new(false)).unwrap();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        b.on_key(key('/'));
        assert!(
            matches!(b.on_key(key('q')), Action::None),
            "typed as part of a name"
        );
        b.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(b.on_key(key('q')), Action::Quit));
        assert!(matches!(b.on_key(key('Q')), Action::Quit));
    }

    #[test]
    fn u_counts_disk_usage_of_the_selection() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-du-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub/deeper")).unwrap();
        fs::write(dir.join("sub/a"), vec![b'x'; 3000]).unwrap();
        fs::write(dir.join("sub/deeper/b"), vec![b'x'; 2000]).unwrap();
        fs::write(dir.join("z"), "").unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        b.resize(100, 10);
        assert_eq!(b.entries[b.sel].name, "sub");
        b.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
        let deadline = Instant::now() + Duration::from_secs(10);
        while b.tick() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let line = b.usage_line(b.usage.as_ref().unwrap());
        assert!(
            line.contains(" on disk (5000 in 2 files, 1 subdirectory)"),
            "{line}"
        );
        assert!(
            !line.contains("sub/"),
            "the selection is already highlighted: {line}"
        );
        assert!(!line.contains('…'), "finished: {line}");

        // Moving to another entry drops the count from the bottom bar.
        b.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        b.draw(&mut Vec::new()).unwrap();
        assert!(b.usage.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_while_jumping_opens_and_capital_o_is_typed() {
        let dir = std::env::temp_dir().join(format!("lyst-browser-o-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in ["fa", "foo"] {
            fs::write(dir.join(n), "").unwrap();
        }
        let mut b = Browser::new(&dir, false, Prefs::new(false)).unwrap();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        for c in "/fO".chars() {
            b.on_key(key(c));
        }
        assert_eq!(b.entries[b.sel].name, "foo");
        assert!(b.message.is_none(), "nothing was opened: {:?}", b.message);
        assert!(matches!(
            b.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Open
        ));
        assert!(b.jump.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_directory_is_an_error() {
        assert!(Browser::new(Path::new("/definitely/not/here"), false, Prefs::new(false)).is_err());
    }

    /// A directory that can be read but not searched (r-- or r-S) lists
    /// names that can't be stat'ed: show them, and say why details are missing.
    #[cfg(unix)]
    #[test]
    fn readable_but_unsearchable_directory_lists_names_with_an_error() {
        use std::os::unix::fs::PermissionsExt;
        // Root ignores permissions, so there's nothing to test.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = std::env::temp_dir().join(format!("lyst-browser-noexec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), vec![b'x'; 600]).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o444)).unwrap();

        let result = Browser::new(&dir, false, Prefs::new(false));
        // Restore permissions before asserting, so a failure still cleans up.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let mut b = result.unwrap();
        let entries: Vec<_> = b
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir, e.size))
            .collect();
        assert!(entries.contains(&("a.txt", false, None)), "{entries:?}");
        // The listing's own file types still mark directories.
        assert!(entries.contains(&("sub", true, None)), "{entries:?}");
        let (msg, is_error) = b
            .message
            .clone()
            .expect("a message about the missing details");
        assert!(is_error && msg.contains("can't examine 2 entries"), "{msg}");

        b.resize(80, 8);
        b.select_name("a.txt");
        let s = screen(&mut b);
        assert!(s.contains("a.txt") && s.contains("sub/"), "{s}");
        // An unknown size shows as "?" in the size column, not as 0.
        assert!(s.contains("       ?  "), "{s}");
    }

    /// The fixture with a second folder, and files and a folder in Zeta.
    fn columns_fixture(tag: &str) -> PathBuf {
        let dir = fixture(tag);
        fs::create_dir_all(dir.join("Alpha")).unwrap();
        fs::create_dir_all(dir.join("Zeta/sub")).unwrap();
        fs::write(dir.join("Zeta/one.txt"), "1").unwrap();
        fs::write(dir.join("Zeta/two.txt"), "x".repeat(50)).unwrap();
        // As the browser has it (macOS's temporary folder is under a link).
        crate::paths::canonicalize(&dir).unwrap()
    }

    #[test]
    fn a_folder_previewed_has_its_size_counted() {
        let dir = columns_fixture("folder-size");
        fs::write(dir.join("Zeta/sub/three.txt"), "x".repeat(100)).unwrap();
        let mut b = Browser::new(&dir, false, Prefs::new(false).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        let title = |b: &mut Browser| {
            let f = frame(b, 98, 12);
            let x = pane_x(b);
            f.screen()
                .contents_between(1, x, 1, 98)
                .trim_end()
                .to_string()
        };
        // Everything under it, as the files' lengths add up.
        b.select_name("Zeta");
        assert_eq!(title(&mut b), " Zeta  3 entries  151 bytes");
        // Moving on stops the count; a file isn't counted, nor "..".
        b.select_name("A.md");
        title(&mut b);
        assert!(b.pane_usage.is_none());
        b.sel = 0;
        let up = title(&mut b);
        assert!(up.ends_with(" entries") && b.pane_usage.is_none(), "{up}");
        // Coming back shows it at once; F5 counts again.
        b.select_name("Zeta");
        b.draw(&mut Vec::new()).unwrap();
        assert!(b.pane_usage.is_none(), "not counted again");
        assert_eq!(title(&mut b), " Zeta  3 entries  151 bytes");
        b.refresh();
        assert!(b.sizes_kept.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sorted_by_size_or_date_the_list_beside_the_preview_shows_it() {
        let dir = columns_fixture("sorted-column");
        let mut b = Browser::new(
            &dir.join("Zeta"),
            false,
            Prefs::new(false).previewing(true).sorted(Sort::Size),
        )
        .unwrap();
        b.set_options(crate::app::test_options());
        // At 100 columns: the parent's 16, then the list, 20 plus the size.
        let f = frame(&mut b, 100, 12);
        let s = f.screen();
        assert_eq!(s.contents_between(1, 43, 1, 44), "│");
        let row = |r: u16| s.contents_between(r, 17, r, 43).trim_end().to_string();
        assert_eq!(row(2), " sub/");
        assert_eq!(row(3), format!(" two.txt{}50", " ".repeat(15)));
        assert_eq!(row(4), format!(" one.txt{}1", " ".repeat(16)));
        // By date, the date; by name or extension, just names.
        b.sort = Sort::Date;
        let f = frame(&mut b, 100, 12);
        assert_eq!(f.screen().contents_between(1, 51, 1, 52), "│");
        let now = short_time(SystemTime::now(), SystemTime::now());
        let day = &now[..6];
        assert!(
            f.screen().contents_between(3, 17, 3, 51).contains(day),
            "{}",
            f.screen().contents_between(3, 17, 3, 51)
        );
        for sort in [Sort::Name, Sort::Ext] {
            b.sort = sort;
            assert_eq!(
                frame(&mut b, 100, 12)
                    .screen()
                    .contents_between(1, 37, 1, 38),
                "│"
            );
        }
        // The bottom line keeps the selection's details.
        b.sort = Sort::Date;
        assert!(b.hides_details());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn left_and_right_move_across_columns_only_when_there_are_columns() {
        let dir = columns_fixture("wide-keys");
        let mut b = Browser::new(&dir, false, Prefs::new(true)).unwrap();
        frame(&mut b, 80, 12);
        assert!(b.grid().1 > 1);
        assert_eq!(b.entries[b.sel].name, "Alpha");
        code(&mut b, KeyCode::Right);
        assert_eq!(
            (b.dir.as_path(), b.entries[b.sel].name.as_str()),
            (dir.as_path(), "Zeta")
        );
        code(&mut b, KeyCode::Left);
        assert_eq!(
            (b.dir.as_path(), b.entries[b.sel].name.as_str()),
            (dir.as_path(), "Alpha")
        );

        // One column, as in a narrow window: they open and go up, as in the list.
        for d in [&dir, &dir.join("Alpha")] {
            fs::write(d.join("n".repeat(30)), "").unwrap();
        }
        b.refresh();
        frame(&mut b, 40, 12);
        assert_eq!(b.grid().1, 1);
        code(&mut b, KeyCode::Right);
        assert_eq!(b.dir, dir.join("Alpha"));
        frame(&mut b, 40, 12);
        assert_eq!(b.grid().1, 1);
        code(&mut b, KeyCode::Left);
        assert_eq!(
            (b.dir.as_path(), b.entries[b.sel].name.as_str()),
            (dir.as_path(), "Alpha")
        );

        // Beside the preview, as in Finder's columns, it's a list, whatever
        // F4 says, and they go up and open.
        b.set_options(crate::app::test_options());
        b.preview = true;
        let f = frame(&mut b, 98, 12);
        assert!(
            f.screen()
                .contents_between(2, 0, 2, 49)
                .starts_with(" Alpha/ ")
        );
        assert!(
            f.screen()
                .contents_between(3, 0, 3, 49)
                .starts_with(" Zeta/ ")
        );
        code(&mut b, KeyCode::Right);
        assert_eq!(b.dir, dir.join("Alpha"));
        code(&mut b, KeyCode::Left);
        assert_eq!(b.dir, dir);
        code(&mut b, KeyCode::F(4));
        assert!(!b.prefs().wide);
        assert!(
            b.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("once the preview is off"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wide_windows_show_the_parent_folder_left_of_the_list() {
        let dir = columns_fixture("columns");
        let mut b =
            Browser::new(&dir.join("Zeta"), false, Prefs::new(false).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        // 100 columns: the parent's column is 16 wide; then the list, just
        // names, as wide as they need but at least 20; then the pane. Each
        // comes after a divider.
        let f = frame(&mut b, 100, 12);
        let s = f.screen();
        for row in 1..=10 {
            assert_eq!(s.contents_between(row, 16, row, 17), "│", "row {row}");
            assert_eq!(s.contents_between(row, 37, row, 38), "│", "row {row}");
        }
        let parent: Vec<String> = (1..=5)
            .map(|r| s.contents_between(r, 0, r, 16).trim_end().to_string())
            .collect();
        assert_eq!(parent, [" Alpha/", " Zeta/", " A.md", " b.txt", " c.rs"]);
        // This folder is marked; its sibling isn't.
        assert_ne!(
            s.cell(2, 3).unwrap().bgcolor(),
            s.cell(1, 3).unwrap().bgcolor()
        );
        assert_eq!(
            s.contents_between(1, 38, 1, 100).trim_end(),
            " sub  0 entries  0 bytes"
        );
        // Just names, as in Finder; the bottom line has the selection's details.
        let list: Vec<String> = (1..=4)
            .map(|r| s.contents_between(r, 17, r, 37).trim_end().to_string())
            .collect();
        assert_eq!(list, [" ..", " sub/", " one.txt", " two.txt"]);
        assert!(
            s.contents_between(11, 0, 11, 100).starts_with(" 20"),
            "{}",
            s.contents_between(11, 0, 11, 100)
        );

        // Below 100 columns, it's the list and the pane.
        let f = frame(&mut b, 99, 12);
        assert_ne!(f.screen().contents_between(1, 16, 1, 17), "│");
        assert_eq!(f.screen().contents_between(1, 20, 1, 21), "│");
        assert_eq!(f.screen().contents_between(1, 0, 1, 20).trim_end(), " ..");

        // A long name widens the list, up to half of what the parent's
        // column leaves, and is cut off there.
        fs::write(dir.join("Zeta").join("n".repeat(40)), "").unwrap();
        b.refresh();
        let f = frame(&mut b, 100, 12);
        let s = f.screen();
        assert_eq!(s.contents_between(1, 58, 1, 59), "│");
        assert_eq!(
            s.contents_between(3, 17, 3, 58).trim_end(),
            format!(" {}…", "n".repeat(38))
        );
        assert_eq!(s.contents_between(4, 17, 4, 58).trim_end(), " one.txt");

        // Not without the pane, nor while finding (matches are from many
        // folders), nor at the top of the file system.
        b.preview = false;
        assert!(
            frame(&mut b, 100, 12)
                .screen()
                .contents_between(1, 0, 1, 10)
                .starts_with(" ..")
        );
        b.preview = true;
        press(&mut b, "F");
        assert!(b.parent_width().is_none());
        // A hidden folder is listed in its parent's column, but not others.
        fs::create_dir(dir.join(".secret")).unwrap();
        b.find = None;
        b.chdir(dir.join(".secret"), None);
        let f = frame(&mut b, 100, 12);
        let parent: Vec<String> = (1..=3)
            .map(|r| {
                f.screen()
                    .contents_between(r, 0, r, 16)
                    .trim_end()
                    .to_string()
            })
            .collect();
        assert_eq!(parent, [" .secret/", " Alpha/", " Zeta/"]);
        assert_ne!(
            f.screen().cell(1, 3).unwrap().bgcolor(),
            f.screen().cell(2, 3).unwrap().bgcolor()
        );
        let mut root =
            Browser::new(Path::new("/"), false, Prefs::new(false).previewing(true)).unwrap();
        root.set_options(crate::app::test_options());
        root.resize(100, 12);
        assert!(root.pane_area().is_some() && root.parent_width().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_previews_are_sorted_as_the_list_is() {
        let dir = columns_fixture("columns-sort");
        let mut b = Browser::new(
            &dir,
            false,
            Prefs::new(false).previewing(true).sorted(Sort::Size),
        )
        .unwrap();
        b.set_options(crate::app::test_options());
        b.select_name("Zeta");
        let shown = |b: &mut Browser| -> Vec<String> {
            let f = frame(b, 120, 12);
            let x = pane_x(b);
            (2..=4)
                .map(|r| {
                    f.screen()
                        .contents_between(r, x, r, 120)
                        .trim_end()
                        .to_string()
                })
                .collect()
        };
        assert_eq!(shown(&mut b), [" sub/", " two.txt", " one.txt"]);
        // Reversed, smallest first; folders still first.
        press(&mut b, "R");
        assert_eq!(shown(&mut b), [" sub/", " one.txt", " two.txt"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clicks_in_the_parent_folder_column() {
        let dir = columns_fixture("columns-click");
        let mut b =
            Browser::new(&dir.join("Zeta"), false, Prefs::new(false).previewing(true)).unwrap();
        b.set_options(crate::app::test_options());
        frame(&mut b, 130, 12);
        let click = |column, row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        // This folder, the divider and the bottom bar do nothing.
        assert!(b.on_mouse(click(3, 2)).is_none());
        assert!(b.on_mouse(click(21, 1)).is_none());
        assert!(b.on_mouse(click(3, 11)).is_none());
        // A folder opens, as in Finder.
        assert!(b.on_mouse(click(3, 1)).is_some());
        assert_eq!(b.dir, dir.join("Alpha"));
        // A file goes up to the parent and selects it.
        frame(&mut b, 130, 12);
        b.on_mouse(click(3, 4));
        assert_eq!(
            (b.dir.as_path(), b.entries[b.sel].name.as_str()),
            (dir.as_path(), "b.txt")
        );
        // The list is offset by the parent's column.
        frame(&mut b, 130, 12);
        b.on_mouse(click(25, 3));
        assert_eq!(b.entries[b.sel].name, "Zeta");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn going_into_a_folder_keeps_the_list_for_the_parent_column() {
        let dir = columns_fixture("columns-keep");
        let mut b = Browser::new(&dir, false, Prefs::new(false).previewing(true)).unwrap();
        b.select_name("Zeta");
        code(&mut b, KeyCode::Enter);
        let (from, kept) = b.parent_list.as_ref().unwrap();
        assert_eq!(from, &dir);
        assert_eq!(
            kept.iter().map(Entry::label).collect::<Vec<_>>(),
            ["Alpha/", "Zeta/", "A.md", "b.txt", "c.rs"]
        );
        // Going up, the new parent is read when it's shown; sorting rereads it.
        code(&mut b, KeyCode::Left);
        assert!(b.parent_list.is_none());
        b.set_options(crate::app::test_options());
        frame(&mut b, 130, 12);
        assert_eq!(b.parent_list.as_ref().unwrap().0, dir.parent().unwrap());
        press(&mut b, "R");
        assert!(b.parent_list.is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
