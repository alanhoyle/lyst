# Plan: lazy random access for huge and compressed files

Status: **phases 1–3 done** (planned November 2026, built December 2026
on the `large-files` branch). Phase 1: steps 1–4 done, step 5 dropped.
Phase 2: bgzip read a block at a time, without `.gzi` support or parallel
decompression. Phase 3: filtering streams; sorting is capped, since
sorting big files isn't expected. Phase 4 (plain gzip) is optional and not
started.

## Problem

A 5 GB `calls.vcf.gz` that decompresses to 40 GB can't be viewed well
today:

- lyst decompresses gzip, bgzip, bzip2, xz and zstd itself
  (`src/compress.rs`), but all at once into memory before showing anything,
  and only up to 1 GB (`MAX_OUTPUT`); past that, it shows the first 1 GB
  with a note. A 40 GB file can't be seen past that point, and even 1 GB
  means a wait and that much RAM.
- Even uncompressed files keep one 8-byte entry per line in the line index.
  For 100 million lines that's about 800 MB, although the file itself is
  memory-mapped.

## Goal

A 5 GB `.vcf.gz` opens instantly, scrolls and jumps anywhere in a few tens
of MB of memory, and keeps table view, search, filter and sort. Whole-file
operations stream through the file in the background instead of loading it.

## Where lyst stands

- `Document` (`src/doc.rs`) holds the whole file as one contiguous slice,
  memory-mapped or owned, plus `line_starts`, the start of every line.
- Whole-file users of `doc.bytes()`:
  - forward search (`App::find`, a regex over all the data)
  - hex view (`draw_hex`)
  - binary and ANSI detection (`looks_binary`, `has_ansi`)
  - the `=` info page (line-ending sample)
  - `cat` mode (`main.rs`)
  - `Source::load`'s check that preprocessor output equals the original
- About 25 call sites use `doc.line(i)`, which returns a slice borrowed from
  that buffer: in `app.rs`, `table.rs`, `rows.rs`, `highlight.rs` and
  `search.rs`.
- Syntax highlighting (`DocHighlighter::spans`) parses from line 0 in
  strides, so jumping to the end of a huge file would parse everything.
- Background work with a progress display already exists for the browser's
  disk usage (`src/usage.rs`, polled from `tick`), which is a pattern to
  reuse.

## Phase 1: read the file in pieces (no new formats)

This phase changes how files are stored, not what's supported. On its own,
it makes huge uncompressed files fast and light.

1. **Hide the storage behind `Document`.** Storage becomes a byte range
   read on demand, with backends for memory-mapped files, in-memory data
   (stdin and preprocessor output), and later compressed files.
   - `line(i)` returns `Cow<[u8]>`: borrowed when memory-mapped, copied
     otherwise.
   - The whole-file users above switch to `read(range)`, `head(n)`, or
     streaming (`copy_to(writer)` for `cat` mode).
   **Done** for the interface; every storage type is still contiguous, so
   `read` and `line` always borrow today:
   - `Document::bytes` is private to `doc.rs`. Outside it there's `read(range)`,
     `head(n)`, `line(i)` (a `Cow`) and `copy_to(writer)` for cat mode.
   - Hex view reads only the screenful it shows.
   - Search reads each piece through `read`, with 4 bytes of context before
     it for `\b` and `^`, and finds line breaks in 64 KB windows. Patterns
     that can match a line break still read the whole text.
   - Sort keys and `rows::build` hold `Cow`s, borrowed when the line is.
   - Line counting (`LineIndex`) still scans the slice directly: phase 2
     gives it a block-by-block path.

2. **Sparse line index.** Record every 1,024th line start instead of every
   line. Line *i* is found by scanning forward from the nearest record with
   `memchr`, at most 1,023 lines. That's about 800 KB for 100 million lines.
   **Done** (`LineIndex` in `src/doc.rs`):
   - It remembers the last line found, so reading lines in order costs
     nothing extra.
   - Follow mode's "was it only appended?" check compares a hash of the old
     line starts instead of the full list.
   - Sort now extracts each row's key once, and `rows::build` reads lines
     in file order, since every lookup by line number is a scan.
   - On a 1 GB, 20-million-line VCF: peak memory 174 MB → 51 MB, open time
     unchanged (0.18 s with the file cached), sort 58 s → 15 s,
     filter 0.25 s → 0.37 s.
3. **Background indexing.** The first screen appears as soon as its lines
   are indexed.
   - The status bar shows "Line 12 of ≥ 3,400,000…" until counting
     finishes.
   - Jumps past the indexed part (`G`, `L` with a large number, `90%`) show
     progress and wait for it; Esc cancels.
   - `View.top_line` must cope with a line count that's still growing.
   **Done**, without a thread:
   - A document counts its first 16 MB of lines when made (`doc::FIRST`);
     one that small is counted whole, as before.
   - The rest is counted a piece at a time on the main thread. `App::tick`
     spends 15 ms at a time on it, and `Ui::waiting` makes the event loop
     poll every 20 ms while it's going.
   - `App::normalize` counts two screens past the top line before clamping.
     That covers scrolling and paging; `G` (top line `usize::MAX`) counts
     everything.
   - `goto_line`, `%`, `reveal` (search hits), the hex-to-text switch,
     backward search (and wrapping round to the bottom) and filter/sort
     count as far as they need. Progress shows after 0.5 s, and Esc stops
     it (`preprocess::stopper`).
   - The status bar shows "of ≥ N" and a percentage by bytes, and the `=`
     page shows "at least N (still counting)".
   - Follow mode on a file over `VERIFY_LIMIT` counts on from the last line
     (`LineIndex::grew`) instead of rescanning.
   - On the 1 GB VCF: first screen at 0.17 s with 341,559 lines counted, and
     all 20 million counted 0.5 s later while idle.

4. **Streaming search.** Search runs in line-aligned chunks on a background
   thread, with progress and Esc to cancel. Matches can't span lines, which
   the one-line prompt already implies; the help text should say so.
   **Done**, on the main thread like step 3, and keeping matches that span
   lines:
   - `Search::forward_steps` and `backward_steps` search 8 MB pieces ending
     at line breaks, in place in the whole text so anchors and `\b` see
     their context. They call `stop` between pieces, which shows progress
     after 0.5 s and stops on Esc ("Search stopped").
   - A match can't cross a piece's end unless the pattern can match a line
     break. An empty match right at a piece's end is left to the next piece,
     since what follows decides `$`.
   - Backward search goes by pieces instead of a regex call per line, and
     finds line starts with `memrchr`, so it no longer needs lines counted.
   - Patterns that can match a line break (`spans_lines`) still search
     forward in one go, and backward in passes of doubling size with `stop`
     between them.
   - Tested against searching the whole text, for many patterns, every
     starting byte and pieces of 1–7 bytes.
   - On the 1 GB VCF: forward 88 → 94 ms, backward with no match
     309 → 90 ms.
5. **Highlighting limit.** Turn syntax highlighting off above roughly
   50 MB, with a status note. Table view doesn't use it.
   **Dropped** (December 2026). The premise was out of date: on a jump, the
   highlighter resumes from a checkpoint at most 16 chunks (4,096 lines)
   back, or starts fresh, so its cost follows the screen, not the file.
   On a 200 MB, 5-million-line Rust file:
   - first screen 26 ms
   - a screen at the end 6.5 ms
   - about 53 µs a line scrolling
   Turning it off would only lose colors. What did grow with the file was
   memory: one checkpoint per 256 lines viewed. Now at most 4,096 are kept
   (`highlight::MAX_CHECKPOINTS`, about a million lines), dropping the ones
   furthest from the screen.

Tests: the existing suite passes unchanged, plus `Document` tests for:

- lines crossing an index record
- CRLF line endings
- no trailing newline
- empty files
- line-for-line equality with a full index

## Phase 2: bgzip (BGZF)

Almost every real `.vcf.gz` is bgzip-compressed, because tabix and
bcftools require it.

1. **Detection by content, not name.** Done: `compress::detect` tells
   bgzip (`Codec::Bgzf`) from plain gzip by the `BC` extra subfield. What
   remains is to read such files lazily instead of through
   `compress::unpack`.
2. **Block map.** Each header's `BSIZE` gives the block's compressed size.
   The block's last 4 bytes (`ISIZE`) give its uncompressed size, at most
   64 KB. Scanning only those gives each block's offset in both the
   compressed file and the decompressed text, without decompressing.
   - A 5 GB file has roughly 300,000 blocks, about 5 MB of map, scanned in
     a few seconds in the background.
   - If `file.gz.gzi` (from `bgzip -i`) exists, read it instead: a count,
     then pairs of little-endian u64 (compressed offset, uncompressed
     offset).
   - The empty 28-byte end-of-file block must be handled.
3. **Blocks decompressed on demand.** An LRU cache of about 256 blocks
   (16 MB). The phase 1 line index runs over the decompressed text, using
   blocks decompressed in parallel on all cores. Expect roughly
   10–30 seconds to count every line of 40 GB on a laptop, with the screen
   usable meanwhile.
4. **Dependency.** `flate2` with the pure-Rust `zlib-rs` backend.
5. **Small extras:**
   - `cat` mode decompresses as it streams, like `zcat`
   - the `=` page shows "BGZF, N blocks, 5.1 GB → 40.3 GB"
   - follow mode stays unavailable for compressed files.

**Done** (`src/bgzf.rs`; `Data::Bgzf` in `src/doc.rs`; `bgzf_document`
in `src/app.rs`):
- A bgzip file on disk is memory-mapped and its blocks mapped from their
  headers and trailers. Blocks are decompressed when read, and the last 256
  are kept. Lines are found and counted by walking blocks in place, and
  counting doesn't evict the blocks on screen.
- Text only: if the contents look like an archive, a data file or binary,
  the file is decompressed whole as before. bgzip on standard input or
  inside a zip is too.
- No `.gzi` support. Mapping the blocks of a 196 MB file (1 GB of text,
  16,128 blocks) takes 7 ms with the file cached and about 0.25 s from
  disk: blocks are smaller than a 16 KB page, so every page is read. A
  `.gzi` would save that, but VCFs rarely come with one. A block map built
  as far as needed would be the other way.
- Counting is single-threaded: all 20 million lines in 0.86 s (0.68 s
  uncompressed). Parallel decompression can wait.
- 1 GB VCF, release build: first screen 0.39 s (0.18 s uncompressed),
  `cat` 1.17 s with 253 MB peak memory (mostly the mapped file). Before,
  it was decompressed into memory and cut at 1 GB.

Tests: a small bgzip writer in the test code (`bgzip` isn't assumed to be
installed), covering:

- lines and CRLF pairs split across block boundaries
- the end-of-file block
- a `.gzi` index
- line-for-line equality with an in-memory document

Also benchmark a generated multi-GB VCF for time to first screen and peak
memory (`/usr/bin/time -l`), and confirm the estimates above before putting
numbers in the README.

## Phase 3: filter and sort at scale

- **`&` filter.** Stream through the file in the background with progress
  and Esc. Keep only the matching lines (`rows.rs` builds a new document of
  them), so memory follows the result size. Stop with a message above about
  1 GB of matches.
- **Sort.** It has to hold every row's key and position. Cap it at around
  5 million rows, and past that refuse with a hint to filter first.

**Done** (`rows::apply`, `rows::fetch`, `Document::each_line`), on the
main thread like search, with progress after half a second and Esc:
- Filters run before sorts (the same result, since the sort is stable), so
  a filter added to a sorted view sorts only the rows it keeps.
- The first filter reads every line straight through (`each_line`) rather
  than listing all line numbers first (160 MB for 20 million lines). Later
  filters, sort keys and the filtered document read the lines they need in
  file order, straight through when they're at least 1 in 256 of them,
  otherwise one by one.
- Sorting big files isn't expected (decided 2026-12-14): filtering is what
  matters for them, so sort speed past the cap isn't worth work.
- Removing a filter when the remaining rows are too many to sort drops the
  sort too, rather than refusing and leaving the filter on.
- Limits (`rows::LIMITS`): 1 GB of kept lines, 5 million sorted rows.
  Past either it refuses with a message: "filter more narrowly", or
  "& filters them first".
- The lines are still counted before filtering, as before: the count, the
  "Showing N of M lines" message and sorting need it.
- 1 GB VCF, 20 million lines (release build, plain / bgzip):
  - filter `chr7\t` (909k lines): 0.39 / 2.9 s → 0.30 / 0.99 s
  - building the filtered document: 0.16 / 0.96 s → 0.15 / 0.85 s
  - filter then sort 909k rows: 1.1 / 4.2 s → 0.83 / 2.25 s
  - sorting all 20 million rows is refused at once
- bgzip is bound by decompression (0.75 s for the whole file on one core);
  decompressing blocks in parallel would help all of these.

## Phase 4 (optional): plain gzip

Plain gzip has no blocks, so it can't be read from the middle. Options,
simplest first:

- **(a) Today's behavior.** Decompressed into memory, up to 1 GB. Fine
  for small files; keep it as the default.
- **(b) Temporary file.** Decompress to a temporary file and memory-map it,
  after checking free disk space and deleting it on exit.
- **(c) zran-style resume points.** One background pass that saves a resume
  point (bit offset plus a 32 KB window) every ~16 MB of output, about
  80 MB of memory for 40 GB. This needs low-level inflate state that
  `flate2` doesn't expose, so it's the riskiest item; treat it as research.

## Found along the way: preprocessors read the whole file

With `LESSOPEN` set (lesspipe), a large plain-text file went through the
preprocessor first. lyst read its whole output into memory to compare
with the file, then showed the memory-mapped file if they matched. A 1 GB
`.txt` peaked at 1.08 GB. Files lyst reads itself (`table::reads_directly`:
`.vcf`, `.csv` and so on) already skipped this.

**Done:** text files of 64 MB or more (`app::LARGE_TEXT`, judged by the
first 8 KB) skip the preprocessor, in the viewer and in previews. Binary
files still go through it however big, since lesspipe is what turns a PDF
or Word document into text. The 1 GB `.txt` now peaks at 53 MB.

## Risks

- **Phase 1 touches the core everywhere:** the `line()` call sites, and a
  view position that has to cope with a growing line count. Keeping phase 1
  free of other changes contains that.
- **The event loop needs a general pattern for background jobs** with
  progress and cancel.
- **Block counts, decompression speed and memory figures are estimates**
  that assume typical bgzip blocks and an SSD.

## Order

Phase 1, then 2, then 3, with a commit after each. Each phase is useful on
its own:

- after phase 1, huge plain files are fast
- after phase 2, `.vcf.gz` files are
- after phase 3, filtering and sorting scale.
