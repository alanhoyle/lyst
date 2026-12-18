# Plan: gyst, a graphical lyst

Status: **not started** (planned December 2026). A separate app in this
repository, sharing lyst's file handling.

## Problem

lyst opens nearly anything, but only in a terminal. The same viewer in a
window would be reachable from the Finder, Explorer or a Linux file
manager ("Open With", drag and drop), and could draw pictures and tables
at full resolution without terminal tricks.

## Goal

gyst is a desktop app for macOS, Linux and Windows, built with
[egui](https://github.com/emilk/egui) (eframe). Its first version has:

- **A browser window:** a file list with a preview beside it, like lyst's
  browser with `P`, and the parent folder's column left of the list when
  the window is wide enough (three columns, as in lyst):
  - sort, hidden files, find by name below a folder, tags
  - a path bar
  - back and up
- **A viewer:** for any file the browser opens, or opened from the command
  line, by drag and drop, or with Open With.
  - **Tabs:** a viewer window holds several files, one tab each.
    Opening a file adds a tab to the frontmost viewer window (a setting
    opens a new window instead). Cmd/Ctrl-W closes a tab, Ctrl-Tab and
    Ctrl-Shift-Tab move between them, and a tab dragged out of the tab
    bar becomes its own window. Each tab keeps its own place, search,
    filter and sort.
  - **Text:** syntax highlighting, wrap, line numbers, hex.
  - **Formats:** tables, archives and comics, data files, RTF, JSON and
    XML, compressed files and pictures, all as lyst shows them.
  - **Search and filter:** search with regular expressions, `&`-style
    filtering, and sorting a table by a column.
  - **Column summary:** a side panel for the table column that's
    selected (clicked or moved to). It shows the column's type
    (integer, number, date or text), how many cells are empty and how
    many values are distinct, then by type:
    - **numbers:** min, max, mean and median, with a histogram
    - **text:** the most common values, with their counts
    - **dates:** the earliest and latest

    It counts the rows shown, so it follows the filter. It's worked out
    in the background (a `job`, cancelled when the column or filter
    changes), with "…" until it's done. Large tables are counted in full
    up to the sort limit (5 million rows); past that it says it counted
    only the first 5 million. The counting goes in `lyst-core`, so lyst
    could show it later too.
  - **Huge files:** opened at once.
- **The same keys as lyst** where they make sense, plus the mouse, menus,
  and the usual shortcuts (Cmd/Ctrl-F, Cmd/Ctrl-O, Cmd/Ctrl-W).

Not in the first version:
- copy, move and delete (the [file operations plan](file-operations.md)
  comes later, off by default as in lyst)
- editing files
- the snapshot tool
- follow mode

## Why egui

- **Pure Rust and cross-platform:** one code base, built by the existing CI
  on all three platforms. No web view or second language.
- **Scales to huge files:** immediate mode means a frame draws only the
  rows in view (`ScrollArea::show_rows`), matching how lyst reads only what
  it shows. Huge files stay instant.
- **Rich text per row:** text with colored spans (`LayoutJob`) takes the
  spans lyst's highlighter already makes. Pictures become textures at full
  resolution.
- **The cost:** it doesn't look native on any platform, and accessibility
  and text selection are weaker than native widgets. A viewer can live
  with both.

## Sharing code with lyst

Most of lyst has no terminal code in it, and becomes a library both apps
use:

- **Shared as they are:** `doc` (memory-mapping, the line index), `bgzf`,
  `compress`, `archive`, `comic`, `data/*`, `table`, `rtf`, `reformat`,
  `search`, `rows` (filter and sort), `job`, `findfiles`, `usage`,
  `owners`, `paths`, `history` and `settings`.
- **New in the library:** `summary`, the column summary's counting, with
  its own tests.
- **Needs untangling first:**
  - **Loading:** `special`, `load_head`, `auto_reformat`, `rtf_document`
    and `data_document` live in `app.rs`. Move them to a `load` module.
  - **Colors:** `highlight` and `encoding` use crossterm's color type. Give
    the library its own RGB color, and let lyst convert it.
  - **Progress:** `preprocess::with_progress` draws a spinner and reads the
    keyboard. Make that a callback, which each app fills in its own way.
  - **Pictures:** `picture` mixes decoding (shared) with drawing in half
    blocks and kitty/iTerm (lyst only). Split it in two.
- **lyst only:** `app`, `ui`, `browser`, `themepick`, the drawing half of
  `picture`, and `filecolors` (LS_COLORS colors could be shared later).

The [snapshot plan](snapshots.md) doesn't need this split. It shares only
drawing, formatting and settings code, in `crates/lyst-common`. If that
exists first, `owners`, `paths` and the generic half of `settings` are
already there, and `lyst-core` depends on it or takes them over.

### Layout

The repository becomes a Cargo workspace, so lyst's binary never builds
egui:

- `crates/lyst-core`: the library
- `crates/lyst`: the terminal app (today's binary)
- `crates/gyst`: the GUI app, which depends on `lyst-core` and eframe

The release builds and packages both apps. Following the two-week rule for
crates, egui/eframe's newest release that's at least two weeks old is
pinned, along with its dependencies.

## Settings

gyst has its own settings file (`config` in `$GYST_CONFIG_DIR`, else
`$XDG_CONFIG_HOME/gyst`, else `~/.config/gyst`). It uses the same format
and the same code as lyst's, but holds its own options:
- window size
- font and size
- light or dark
- theme
- wrap
- preview on or off
- open files in tabs or new windows

It never writes lyst's file.

## Steps

Each step gets its own commit, and lyst's tests pass after each:

1. **The library split:** the workspace, `lyst-core`, and the untangling
   above. lyst behaves exactly as before.
2. **A gyst window with the viewer for text:**
   - drawing only the visible rows, so huge files stay instant
   - highlighting via the shared spans
   - wrap, line numbers, hex
   - go to line
   - opening from the command line and by drag and drop
   - tabs: opening into a tab, closing, switching, and dragging one out
     into its own window
3. **Search and filter:** a find bar with regex and history, matches
   highlighted, `&`-style filtering, and the status line.
4. **Everything lyst converts:**
   - tables, with a pinned header, column widths and sorting
   - the column summary panel, with `summary` in `lyst-core`
   - archive listings, with Enter opening a file inside
   - comics, turning pages
   - data files, RTF, JSON and XML
   - compressed files
5. **Pictures** at full resolution, fitted, with their metadata table.
6. **The browser window:**
   - the list, with sorting and hidden files
   - the preview pane, on a background thread like lyst's `preview::Loader`
   - the parent folder's column when the window is wide enough
   - find by name below a folder
   - tags
   - a path bar, back and up
7. **Platform integration:**
   - macOS: an `.app` bundle with file associations and Open With
   - Windows: an `.exe` with an icon
   - Linux: a `.desktop` file
   - the release packages, and a README section

## Tests

- **lyst-core:** keeps all of lyst's tests that aren't about the terminal,
  moved with their modules. `summary` gets its own: each type detected,
  empty cells, a filter changing the counts, and the row limit.
- **gyst's view logic** (what rows are visible, what's selected, what a key
  does) is kept out of the drawing code and tested like lyst's `App`,
  without a window.
- **Screens:** egui can run headless. A few tests render frames of
  `samples/` files (text, a table, a picture) and check the text laid out.
  The rest is checked by hand on each platform.

## Risks

- **The library split** touches lyst's whole code base. It needs care
  (and its own commit), but it's mechanical, and lyst's tests guard it.
- **Size:** eframe adds a few MB to gyst only. lyst stays as it is.
- **Linux:** eframe needs a display and GPU drivers (wgpu, or glow on
  OpenGL). Older or remote (X11 forwarding) setups may need the glow
  backend.
- **macOS packaging:** an `.app` that isn't notarized warns on first open.
  Signing and notarizing need an Apple developer account, so they're out
  of scope at first.
- **Fonts:** CJK and emoji need fallback fonts bundled or found on the
  system, which egui doesn't do by itself.

## Open questions

- Should gyst also open as a "Quick Look"-style single window from the
  browser, or always as separate windows?
- Should the two apps share a theme, or does gyst follow the system's light
  or dark mode by default?
- Should lyst get a key (or `--gui`) that opens the current file in gyst?
- Should the column summary come to lyst too, say as a key that shows it
  in a pop-up?
