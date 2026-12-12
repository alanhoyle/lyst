# Plan: a preview pane in the file browser

Status: **phases 1 to 4 done** (December 2026); kitty and sixel images not started.

## Problem

The browser is lyst's main difference from `less`, `bat` and `moor`, but
to see what a file holds you have to open it (Enter), look, and go back
(`X`). Going through a directory of unfamiliar files, such as a pipeline's
output, means doing that once per file. ranger, yazi, lf and mc's quick
view show the selected file next to the list as you move.

## Goal

When the pane is on, the browser splits in two: the file list on the left
and, on the right, the selected file shown as lyst would show it (with
highlighting, table view, hex, archive listing or media metadata), updated
as the selection moves. Moving through the list stays instant whatever is
selected, even a 5 GB `.vcf.gz`, a FIFO, or a file on a slow network mount.

```text
 /data/run42                              │ calls.vcf.gz   VCF  bgzip  12.4M
 ..                        <DIR>          │ #CHROM POS     ID  REF ALT QUAL
 logs/                     <DIR>          │ chr1   10177   .   A   AC  45
•calls.vcf.gz              12.4M  2026-…  │ chr1   10352   .   T   TA  32
 counts.tsv               880.1K  2026-…  │ …
 report.html               44.0K  2026-…  │
```

The pane doesn't take the keyboard focus. Keys keep working on the list,
and Enter opens the full viewer as it does now.

## Where lyst stands

- `Ui` (`src/ui.rs`) holds either a `Browser` or an `App` (the viewer) and
  sends each draw, key, mouse event and tick to one of them.
  `open_selected` builds the `App` from `Source::load`.
- `Browser::draw` (`src/browser.rs`) paints full-width rows. `draw_list`
  sizes the name column from `self.width`, and `grid()` uses `self.width`
  for the `F4` wide view.
- `App::draw` (`src/app.rs`) paints the whole screen: the status bar on
  row 0, content on rows `1..height-1` (`draw_text`, `draw_table`,
  `draw_hex`, `draw_page`) and the bottom bar. It takes its size from
  `terminal::size()` in `App::new`, and `resize` changes it.
- `Painter` (`src/app.rs`) builds one row and `finish` writes it with
  `cursor::MoveTo(0, y)`. Every row starts at column 0. The viewer has 9
  `finish` calls, the browser 5 and the theme picker 2.
- `Source::load` is what makes a file look right. It handles FIFOs,
  archives, data files (`special`), decompression, preprocessors
  (`LESSOPEN`) and plain files. It runs on the UI thread and can be slow:
  - it decompresses up to 1 GB (`compress::MAX_OUTPUT`)
  - it reads whole spreadsheets, R files and 256 MB of BAM text
  - it spawns preprocessor commands
  - it **reads FIFOs to the end, which blocks forever on a pipe nobody
    writes to**
- Slow steps go through `preprocess::with_progress`, which draws a spinner
  on the bottom row and **reads keyboard events** to catch Esc. Whether it
  does so depends on `FEEDBACK`, a process-wide static, so the same call
  on a background thread would draw over the browser and swallow the
  user's keys.
- `src/usage.rs` (`U`) and `src/findfiles.rs` (`F`) already run work on a
  thread that `Browser::tick` polls. That pattern can be reused.
- Free browser keys include `p`/`P` and `F6`. In the viewer `P` pins the
  first column, but the two key maps are separate.

## Design

### Layout

- `P` (and `F6`, to match the other F-key toggles) turns the pane on and
  off. `--preview` / `--no-preview` set it at startup, it's saved with
  Ctrl-S like the other browser settings (`Prefs`, `src/settings.rs`), and
  the help page and README list it.
- The pane takes the right 50% (configurable later), split by a `│`
  column. The list keeps at least 40 columns. Below about 90 columns in
  total, the pane hides itself and the bottom bar says so; widening the
  terminal brings it back.
- The `F4` wide view fills only the left part: `grid()` and `draw_list`
  use a `list_width()` in place of `self.width`. The permissions column
  already drops out when the list is narrow.
- The browser's status bar and bottom bar stay full width. The pane's first
  row is a title: the name, then the format, codec and size flags the
  viewer's status bar shows (`VCF  bgzip  12.4M`).

### Drawing: reuse the viewer, in a rectangle

Showing the file "as lyst would" means table layout, highlighting, hex,
ANSI colors and encodings. All of that lives in `App`, so the pane holds a
real `App` instead of a second renderer.

1. **`Painter` gets a left edge.** `Painter::new_at(x, width)` and
   `finish` moves to `(x, y)`. `Painter::new(width)` stays as
   `new_at(0, width)`, so existing call sites don't change.
2. **`App` gets a frame.** A `frame: Rect { x, y, w, h }` replaces
   `width`/`height`, and `chrome: bool` says whether the status and bottom
   bars are drawn. The full-screen viewer is `chrome: true` with the whole
   terminal as its frame, which is today's behavior. `App::preview(doc,
   opts, rect)` builds one with `chrome: false`, `from_browser` set, and no
   follow mode.
3. The 9 `finish(out, y, …)` calls in the viewer become
   `finish(out, self.frame.y + y, …)` on painters made with
   `new_at(self.frame.x, …)`. `text_rows()` and the other size helpers read
   the frame. Without chrome, content starts at the frame's top row.
4. `App::draw` stops issuing `BeginSynchronizedUpdate`, `Clear` and
   `flush` when it has no chrome. The browser's frame wraps the whole
   screen, pane included, in one synchronized update, so nothing flickers.
5. The viewer's existing tests hold `chrome: true`, so they check that the
   refactor doesn't change the full-screen output. Add a test that
   renders with a frame of `x = 40` and checks that no row is written left
   of column 40.

### Loading: off the UI thread, bounded, cancellable

The pane is only worth having if moving through the list never waits on a
file. Loading is a background job, like `U` and `F`:

1. **Debounce.** When the selection changes, the pane shows the new name
   with `loading…`. The load starts once the selection has been still for
   about 80 ms, so holding ↓ doesn't start a load for every file. `tick`
   checks the time.
2. **One job at a time, with a cancel flag.** A new selection sets the old
   job's `AtomicBool` and starts a new one. Results come back over a
   channel tagged with the path and a generation number, so stale results
   are dropped. A job that doesn't notice the flag (calamine on a bad file,
   as `with_progress` already allows for) is detached. A counter limits
   this to 2 or 3 detached threads, after which the pane says `busy`
   instead of starting more.
3. **No keyboard and no spinner from background loads.** Make the
   feedback mode per thread (thread-local, or passed down) instead of the
   process-wide `FEEDBACK`. That way, `with_progress` on a preview thread
   runs the work and polls the cancel flag without drawing or reading
   events. The pane's `loading…` (with elapsed time after a second) is the
   only progress shown.
4. **`Source::load_preview(limits)`** is the same pipeline as `load`, with
   limits passed down:
   - **Non-regular files** (FIFOs, sockets, devices): never opened. The
     pane says "named pipe: Enter to read it".
   - **Directories**: the entry count and the first screenful of names
     (`read_dir`, capped), like a mini browser.
   - **Plain files**: memory-mapped as now (cheap). The pane only draws the
     first screen. Binary detection and highlighting read only the head.
   - **Compressed files**: decompress at most `PREVIEW_OUTPUT` (about
     4 MB, and whole lines) instead of 1 GB. Table view gets enough to find
     the header and the first rows. A VCF header longer than that limit
     would need it raised; the limit is a constant so this is easy to
     tune.
   - **BAM/BCF**: stop after about 1 MB of text (the reader already has a
     256 MB limit; make it a parameter).
   - **Archive listings**: the first N entries. A `.tar.gz` listing reads
     the whole stream, so it stops at the limit and says "first N entries".
   - **Spreadsheets, R and NumPy**: these can't stream. Preview them when
     they're under a size limit (about 50 MB). Above it, show their `=`
     page summary (size and type) with "Enter to open".
   - **Media metadata**: already only reads headers.
   - **Preprocessors**: run them (they're how PDFs and Word files get
     previewed), with the cancel flag killing the process group as
     cancelling does now, and a timeout of a few seconds.
     `--no-preview-preprocess` turns them off for people whose `LESSOPEN`
     is slow.
   - A truncated document says so in the pane's title (`first 4 MB`), the
     same way `note` does in the viewer.
5. **Small cache.** Keep the last few previews, keyed by path, size and
   mtime, so going back and forth doesn't load them again. Only `App`s of
   memory-mapped or small documents are kept, to limit memory to a few
   tens of MB.

### Interaction

- Keys go to the list, as now. Enter opens the full viewer. If the preview
  holds the whole file (not truncated by a limit), the viewer takes over
  its `Document` instead of loading it again, at the same position.
  Otherwise it loads as now.
- `Shift+↑/↓` and `Shift+PgUp/PgDn` scroll the preview. These can be added
  later; with them, the preview's `App` keeps its scroll position while it
  stays selected.
- Mouse: the wheel over the pane scrolls it, the wheel over the list scrolls
  the list, and a click in the pane does nothing (or opens the file, which
  is still to be decided). `Browser::on_mouse` checks the column before
  turning a row into an entry.
- Find mode (`F`) and jump (`/`) update the preview as their selection
  moves. The help page (`h`) and the `J` suggestions take the whole width
  and hide the pane while they're open.
- Tagging, `U`, `E`, `O`, `W`, `#` and `Y` don't change.

## Phases

1. **Layout and plain text, synchronously.** Painter's left edge, `App`'s
   frame and `chrome`, `list_width()`, the `P` toggle, and previews of
   regular files only through `Document::open` (memory-mapped, so it's
   instant). The pane shows the first screen with highlighting, or hex for
   binary files. Directories and non-regular files show their summaries.
   This phase delivers most of the value and covers all the drawing work,
   with almost no risk of hanging.

   **As built:** `src/preview.rs` loads on the UI thread when the
   selection changes. It reads at most the first 1 MB of a regular file
   (`Document::open_range`, so a huge file isn't indexed in full) and says
   so in the title. It uses `data::detect`, `archive::detect` and
   `compress::detect`, which only read the start of the file, to describe
   files that are shown converted rather than converting them.
   Preprocessors aren't run. The pane hides itself below 90 columns; turning
   it on there says why. Scrolling the preview, `loading…` and the cache
   wait for phases 2 and 3. A file on a slow mount can still stall the UI
   until phase 2.
2. **The background loader.** Per-thread feedback, debounce, cancellation,
   `load_preview` with limits, then compressed files, tables, archives, data
   files, media and preprocessors, in that order.

   **As built:** `src/job.rs` gives a background thread its cancel flag and
   limits (`Limits::PREVIEW`: 4 MB decompressed, 1 MB of converted text,
   1,000 archive entries, 4 MB and 5 seconds of preprocessor output). In a
   job, `preprocess::feedback` is `None`, so nothing draws a spinner or reads
   the keyboard, and `with_progress` carries the job to the thread it
   starts. Canceling kills a running preprocessor. `preview::Loader` starts
   a read 80 ms after the selection stops, on a thread of its own, keeps at
   most 3 running (canceled ones included) and says `busy` past that. The
   browser builds the `App` from the `Document` read, on the UI thread, and
   the event loop polls every 20 ms while a preview is pending.
   `app::load_head` is `Source::load` for previews: `special` (data files,
   archives, decompression) within the job's limits, then the first 1 MB,
   then the preprocessor, whose output is used unless it's the file itself.
   Spreadsheets, NumPy and R files over 50 MB are described, not read.
   Previews no longer `stat` the file on every frame; F5 rereads them.
3. **Polish.** The cache, handing the document to the viewer on Enter,
   scrolling the preview, the mouse, the `--preview*` options and saving
   them in settings.

   **As built:** Shift with Up/Down, PgUp/PgDn, Home/End and Left/Right
   scrolls the preview, and the wheel over the pane does (clicks there
   still do nothing). Some terminals keep Shift+arrows or Shift+PgUp for
   themselves, so the wheel may be the only way there. Enter opens the
   viewer at the preview's top line, and takes over the preview's
   `Document` when it's converted and nothing was cut short
   (`Preview::complete`). A plain file is opened again in full, so it's
   memory-mapped and can be followed. The last 8 previews are kept, keyed by
   path and the listing's size and modification time. They're dropped on F5,
   on a change to the viewer's settings, and when the window's height
   changes.
4. **Optional:** image previews in terminals that support them (kitty
   graphics or sixel, for example with the `ratatui-image` crate's protocol
   code). Without that support, images keep their metadata table.

   **As built:** half blocks instead (`src/picture.rs`): `▀` in the top
   pixel's color on the bottom pixel's, two pixels a cell. That works in any
   terminal with color and draws like text, so moving on simply draws over
   it. The kitty and sixel protocols draw outside the text cells, so the
   pane would have to clear their images itself, and neither could be
   checked here (tmux shows neither). They'd still be worth adding for
   terminals that have them; this would remain the fallback.
   - The `image` crate decodes JPEG, PNG, GIF, WebP, TIFF, BMP and ICO
     (about 1.1 MB more in the release binary), on the preview thread,
     turned by the EXIF orientation, with decoding limited to 512 MB.
     Other formats keep their metadata table only.
   - The picture takes two thirds of a pane 12 or more rows high (all of a
     shorter one), keeps its proportions, and is scaled up to at most twice
     its size. The metadata table goes under it, after a blank row.
   - 24-bit color when `COLORTERM` is `truecolor` or `24bit`, otherwise the
     nearest of the 256-color palette's cube and grays. Some terminals have
     24-bit color without saying so, and get the 256-color palette.
   - Transparent pixels show the theme's background.
   - Previews are now dropped when the window's width changes too, since
     pictures are scaled to the pane.
   - The full viewer draws pictures too, fitted to the screen and centered,
     with `I` switching to the metadata table. It decodes them only for a
     regular file on disk, not for an image taken from an archive, and never
     in a preview's viewer, which the pane draws itself.

## Tests

The existing tests already use the right patterns: `screen(b)` strips
escapes from a browser frame, and fixtures are temporary directories.

- Layout: at 120×30 the list fits in its width and the pane's title shows
  the selected name. At 80 columns the pane hides itself with a message.
  `F4` with the pane on still fits.
- Drawing: the viewer's full-screen output doesn't change (the existing
  tests), and a framed `App` writes nothing left of its `x`.
- Loader:
  - a FIFO (Unix) is never opened, which the test checks by finishing
    rather than hanging
  - a gzip file larger than the limit loads only the limit and says so
  - cancelling a slow job (a test job that waits on the flag) drops its
    result
  - a stale result for a previous selection is ignored
  - holding ↓ through 50 files starts at most a couple of loads
- No key theft: while a preview job runs, keys sent to the browser are
  handled by the browser. This means testing with the feedback mode set to
  `Screen` on the UI thread.
- Settings: `--preview` round-trips through the config file and Ctrl-S.

## Risks

- **The `App` refactor touches every draw path.** The full-screen tests
  limit the risk. Doing it as its own commit, with no change in behavior,
  before adding the pane makes it easier to review.
- **Keyboard theft or stray spinners** from `with_progress` on a background
  thread, if per-thread feedback misses a call path. The "no key theft"
  test above is the guard.
- **Detached threads** that never finish (a stuck network mount, a reader
  looping forever) use memory and CPU. The cap on detached threads and the
  `busy` state stop them piling up, but they can't be killed.
- **Preprocessors** run user-configured commands on every file you stop on.
  That's what `less` users expect when they open a file, but previews do it
  without asking. The opt-out flag and the timeout cover this, and it
  should be documented.
- **Truncated previews can differ from the full view.** For example, a
  table whose header comes after the limit shows as plain text. The title
  says the preview is partial, and Enter always loads the file fully.
- **Wide characters at the split.** `Painter` already stops at its width,
  so a double-width character that doesn't fit is dropped instead of
  overflowing into the pane. The divider column keeps the two sides apart.

## Decided

- The pane starts off. It changes the familiar LIST-style screen and
  starts reading files as you move. `P`, `--preview` or a saved setting
  turns it on.

## Open questions

- Is `P` the right key (`F6` as well)? Should the pane go on the right or
  at the bottom (a bottom option for tall, narrow terminals)?
- Should a click in the pane open the file, or do nothing?
- What should the default limits be (4 MB of decompressed text, 50 MB for
  spreadsheets)? Both are guesses, to measure on real files in phase 2.
