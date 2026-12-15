# lyst

`lyst` is a modern Rust tool inspired by Vernon Buerg's classic DOS file viewer
**LIST.COM**: a fast, read-only pager with single-key commands, a status line,
hex view, syntax highlighting, and search.

Buerg's LIST.COM was one of my most-used utilities under DOS and Windows. I
looked for replacements over the years. In the absence of finding one, I finally
turned to AI tools to build my own.

> **Note:** lyst is vibe coded. Its code, tests, and most documentation were
> written by ([Claude Code](https://claude.com/claude-code)) working from my
> requests and feedback, not written line by line by hand. It has an automated
> test suite and is built and tested on Linux, macOS, and Windows.

![lyst browsing the sample files: a CSV in table view, sorted; a gzipped VCF filtered and sorted; an Excel workbook's sheet and a BAM file as tables; Rust syntax highlighting and the hex view; then a VCF opened from inside a tar.gz](demo/lyst.gif)

_Recorded with [VHS](https://github.com/charmbracelet/vhs) from
[demo/demo.tape](demo/demo.tape); rerun `vhs demo/demo.tape` to recreate after
building a release with `cargo build --release`._

## Install

Download a binary for Linux (x86_64 or arm64; static, for any distribution),
macOS (Apple Silicon or Intel) or Windows from the
[latest release](https://github.com/alanhoyle/lyst/releases/latest), unpack it,
and put `lyst` (or `lyst.exe`) somewhere on your `PATH`. `SHA256SUMS` lists each
download's checksum.

macOS marks files downloaded in a browser as quarantined, and the binary isn't
signed, so the first run is refused. Clear the mark with:

```shell
xattr -d com.apple.quarantine lyst
```

Or build it with [Rust](https://rustup.rs) (1.95 or later):

```shell
cargo install --git https://github.com/alanhoyle/lyst
```

## Usage

```shell
lyst                 # browse the current directory
lyst ~/src           # browse a directory
lyst file.txt other.log
some-command | lyst
```

lyst writes only two files: the list of recently visited directories (see the
browser's `J` below) and, when you save them, your [settings](#settings).

## Try it

The [samples](samples/README.md) folder holds small files in most of the formats
lyst reads. From a clone of this repository (they aren't part of a binary
install):

```shell
lyst samples                  # browse: arrows move, Enter views, ← goes up
lyst samples/variants.vcf     # a table: ←/→ pick a column, < or > sort, & filters
lyst samples/project.tar.gz   # an archive: Enter views a member, X returns
```

The table keys work the same on a file opened from an archive, a compressed
file (`gzip -k samples/variants.vcf`, then `lyst samples/variants.vcf.gz`), a
spreadsheet (`samples/study.xlsx`) or a BAM file (`samples/reads.bam`). `h`
lists every key.

## Features

- File browser like LIST's opening screen: `..`, directories, then files with
  size, date and (on Unix) permissions, under a header that totals the files'
  sizes. `h` shows all its keys.
  - Names are colored by file type as `ls` colors them: from `LS_COLORS`
    (GNU ls; extensions too, if `dircolors` set them), else `LSCOLORS` (BSD
    and macOS ls), else `ls`'s own defaults. `--no-ls-colors` turns this off,
    and `--classic` keeps its DOS colors
  - Arrows/PgUp/PgDn/Home/End move, Enter views, ← or Backspace goes up, `~`
    goes home, `Q` or Esc quits
  - `/` then the start of a name jumps to it (`/` again for the next match)
  - `F` finds files and directories by name anywhere below the current
    directory, searching in the background as you type; every word typed must
    appear in the path
  - `J` prompts for a directory to go to, with suggestions and Tab completion;
    left empty, it lists recently visited directories, which are remembered
    between runs (in `~/.local/state/lyst/dirs`). `-`
    goes back to the previous directory
  - Space tags files; Enter then views just the tagged ones, with `[`/`]`
    stepping through them. Esc clears the tags
  - `U` totals the disk usage of the selection in the background, like `du`; `Y`
    copies its full path
  - `#` starts a shell (`$SHELL`, or `cmd` on Windows) in the current directory;
    exiting it returns to the browser, rereading the directory. `LYST_SHELL=1`
    is set in that shell
  - `F2` sorts by name, extension, size or date, `F3` shows dotfiles, and `F4`
    switches to a compact multi-column view (start with them set using
    `--sort`, `--hidden` and `--wide`)
  - `P` (or `F6`) shows the selected entry in a pane beside the list, in
    windows at least 90 columns wide (start with it on using `--preview`).
    It shows the file as the viewer does (highlighting, table view, hex,
    archive listings, data and media files, the input preprocessor), but
    only as much as a preview needs: the first 1 MB of a plain file, the
    first 4 MB of a compressed one, an archive's first 1,000 entries.
    Spreadsheets, NumPy and R files over 50 MB aren't read. Directories list
    their contents, and named pipes and devices aren't opened. Previews are
    read in the background, so moving through the list never waits on a
    file; one is read once the selection stops moving, and the pane says
    `loading…` if it takes a moment. A preprocessor gets 5 seconds;
    `--no-preview-preprocess` keeps previews from running it at all.
    Shift with the arrows, PgUp/PgDn or Home/End scrolls the preview, as
    the mouse wheel over it does, and Enter views the file from where the
    preview was scrolled to (a compressed or converted file that was
    previewed whole isn't read again). The last few previews are kept, so
    going back to a file shows it at once; F5 rereads them.
    Images (JPEG, PNG, GIF, WebP, TIFF, BMP and ICO, read with
    [image](https://crates.io/crates/image)) are drawn in the pane above
    their metadata, with half-block characters, two pixels to a character,
    so it works in any terminal with color. They're in 24-bit color where
    `COLORTERM` says the terminal has it (`truecolor` or `24bit`), and in its
    256 colors otherwise. Other image formats show their metadata only.
    Enter views the picture full screen
  - From the viewer, `X`/Esc returns to the list, `[`/`]` step through the
    directory's files, and `B` opens the browser at the current file
- `O` opens the file you're viewing in the OS's default application (`open` on
  macOS, `xdg-open` on Linux, `start` on Windows)
- `V` edits the file you're viewing (`E` or `V` in the browser) in `$VISUAL` or
  `$EDITOR`, falling back to `vi` (Notepad on Windows), then reloads it at the
  same line. The setting can include arguments, like `code --wait`. Files that
  don't look like text get a warning first; press the key again to edit anyway
- `W` (capital; `w` or `W` in the browser) opens the file in your default web
  browser, or `$BROWSER` if set: handy for HTML, SVG, PDFs and images
- Syntax highlighting for ~200 languages (syntect with bat's syntax and theme
  collection, pure Rust, no external tools). Detected from the file name,
  extension, or shebang line; `S` toggles it. The default `ansi` theme uses your
  terminal's palette. `K` opens a theme picker: each theme is shown on a line
  of code, and on the file itself as you move to it; Enter keeps it, Esc goes
  back, and Ctrl-S saves it as the default. `--theme NAME` picks one from the
  command line (`--list-themes` shows each built-in theme with a line of code
  in it), and `--syntax rust` forces a language; add your own Sublime syntaxes
  and themes (see below)
- Input preprocessors, compatible with less's `LESSOPEN`/`LESSCLOSE`
  (`LYST_OPEN`/`LYST_CLOSE` take precedence; `--no-preprocess` disables).
  Supports `|cmd %s`, `||cmd %s`, the `|-` stdin variants, and the
  replacement-file form. Works with `lesspipe` to view PDFs, Word documents,
  etc. The preprocessor's name appears in the status bar. Text files of
  64 MB or more are shown as they are, without it: it would pass them
  through unchanged, but lyst would have to read all of its output to know
  that
- Compressed files (gzip, bgzip, bzip2, xz and zstd) are decompressed by lyst
  itself, recognized by their contents, from files, standard input, or inside
  archives. `calls.vcf.gz` opens in table view, `project.tar.xz` as an archive
  listing, and `counts.npy.gz` as a table. The codec shows in the status bar
  and on the `=` page. bgzip text files (as tabix and bcftools use) are read a
  block at a time, so any size opens at once, and the `=` page shows how many
  blocks. Others are decompressed into memory before being shown, up
  to 1 GB; past that the first 1 GB is shown, with a message. Damaged or
  truncated files show as much as can be decompressed. This takes priority
  over a preprocessor, except when the decompressed contents are binary (a
  `.pdf.gz`, say), which the preprocessor gets if it takes them. Follow mode
  isn't available for compressed files
- Table view for delimited text, on automatically (compressed too, like
  `calls.vcf.gz`) for:
  - `.csv`, `.tsv` and `.tab`
  - VCF, SAM, GTF and GFF
  - BED, bedGraph, narrowPeak, broadPeak and BEDPE
  - PAF (minimap2), PSL (BLAT), BLAST tabular output (`.m8`, `.blast6`,
    `.outfmt6`), FASTA/FASTQ indexes (`.fai`), genePred and refFlat
  - MAF mutation annotation files (but not `##maf` multiple alignments)
  - Matrix Market `.mtx`, with its line of dimensions pinned at the top
  - output files named by their tools: 10x Genomics' `features.tsv`,
    `genes.tsv` and `barcodes.tsv`, featureCounts (recognized by its first
    line), salmon's `quant.sf`, RSEM's `.genes.results`/`.isoforms.results`,
    and STAR's `SJ.out.tab` and `ReadsPerGene.out.tab`

  `D` toggles it for any file, guessing the separator (tab, comma, semicolon or
  `|`). Columns line up and get alternating colors (`S` toggles them), ←/→
  select a column, scrolling to it as needed, and the header row stays pinned
  at the top as you scroll. The status bar names the selected column: from the
  file's header line, or else from the format's specification for files
  without one (`QNAME`, `FLAG`, ... in SAM; `qname`, `qlen`, ... in PAF).
  Metadata lines (`##` in VCF, `@` in SAM, `track`/`browser` in BED,
  `psLayout` in PSL, `%` in Matrix Market) are shown as plain text, and the
  `#CHROM` or `#chrom` line is used as the header. Fields wider than 40
  columns are cut off with `…`. CSV quoting is handled within a line, but a
  quoted field containing a line break ends the row there. The first column stays in view as you scroll
  right (`P` toggles). `<` and `>` sort the rows by the selected column (←/→
  move the selection, shown highlighted in the header), descending or ascending:
  numbers by value, and text naturally, so `chr2` comes before `chr10`.
  Up to 5 million rows are sorted; past that, `&` filters them first
- `&` shows only the lines matching a pattern (`&!pattern`: lines that don't
  match), like `less`; `&` then Enter shows all lines again. Line numbers stay
  those of the file, and in a table the header stays. Up to 1 GB of matching
  lines are kept; a slow filter or sort shows progress, and Esc stops it
- `y` copies the current line (the one with the search match, else the top
  line), `Y` the file's path, using the terminal's clipboard (OSC 52), so it
  works over SSH too
- `=` shows file information: path, size, modification time, permissions, owner,
  line count, line endings, type, and the MIME type recognized from the file's
  contents (with [`infer`](https://crates.io/crates/infer))
- ANSI color escapes rendered as colors when present (like `less -R`), e.g.
  `git log --color | lyst`; `C` toggles, `--no-ansi` disables
- Opens large files at once: they're memory-mapped rather than read in, and
  shown as soon as their first 16 MB of lines are counted. The rest are
  counted while you look, and the status bar says "Line 1 of ≥ 341559" until
  that's done. Jumping further (`G`, a line number, `%`, a search hit, or a
  filter or sort, which need every line) counts as far as it needs to,
  showing progress after half a second; Esc stops it. Searching does the
  same, 8 MB at a time (a regex that can match a line break, like `a\sb`,
  still searches in one go going forward). The line index keeps
  the start of every 1,024th line only, about 1 MB for 100 million lines.
  bgzip files are read a block at a time; other compressed files are
  still decompressed into memory, up to 1 GB (see
  [docs/plans/large-files.md](docs/plans/large-files.md))
- Single-key LIST-style commands: `F` find, `A` again, `L` go to line, `w` wrap,
  `H` hex, `X` exit, `h` help; vi-style `j`/`k`/`g`/`G`/`/`/`n`/`N` also work
- Literal or regex search (`R`), smart case, match highlighting, wraps around
- Zip and tar archives (plain or compressed: `.tar.gz`, `.tar.bz2`,
  `.tar.xz`, `.tar.zst`) show their table of contents, like `unzip -l` or
  `tar -tvf`: a table of mode, owner, size, compressed size (zip), date and
  name, so `<`/`>` sort it and `&` filters it. Up/Down select a file and Enter
  (or a double-click) views it, with highlighting and table view as usual; `X`
  returns to the listing, and an archive inside an archive opens as a listing
  too. Only the chosen file is read: in place from a tar (instant, any size),
  decompressed on its own from a zip, and from a `.tar.gz` by decompressing up
  to it (about 1 GB of contents a second; files over 1 GB from a zip or tar.gz
  aren't opened). Other compressed tars are decompressed whole when opened,
  like any compressed file. Archives are recognized by their contents, not their names,
  and take priority over a preprocessor. Slow listings and opens show progress,
  and Esc cancels
- Data files as tables, recognized by their contents:
  - Spreadsheets (`.xlsx`, `.xls`, `.xlsb`, `.ods`, read with
    [calamine](https://crates.io/crates/calamine)) list their sheets; Enter
    shows one. Cells show their values (a formula's last result), dates as
    `2024-03-04`
  - NumPy `.npy` arrays, and `.npz` files of them (listed, like a workbook):
    1-D arrays as a column, 2-D as rows and columns, more dimensions as a row
    per index. Numbers, booleans, text and datetimes; not pickled objects
  - R's `.rds` and `.RData` files (gzip, bzip2 or xz compressed, or not):
    data frames and tibbles, matrices and vectors as tables, with factors'
    levels, dates and `NA`; workspaces, lists and S4 objects list their
    contents. Functions and environments are only named
  - BAM and BCF files (read with [noodles](https://github.com/zaeleus/noodles))
    as the SAM or VCF text they hold, header included, like `samtools view -h`
    or `bcftools view`, so they get SAM and VCF table view, sorting and
    filtering. Reading stops after 256 MB of text, about a million short-read
    alignments, with a message; a damaged file shows the records before the
    damage. Index-based region queries aren't supported (yet)
  - Images, audio and video as a table of their metadata, one row per field
    under a section (Image, Exif, GPS, Audio, ID3v2, Video, ...), to search,
    filter or sort like any table:
    - Images (JPEG, PNG, GIF, WebP, TIFF, CR2, BMP, HEIF/HEIC, AVIF, JPEG XL,
      PSD, ICO): dimensions, and EXIF (read with
      [nom-exif](https://crates.io/crates/nom-exif)) such as camera, exposure
      and date taken, with the GPS position in decimal degrees
    - Audio (MP3, FLAC, Ogg, Opus, WAV, AIFF, M4A, AAC, APE; read with
      [lofty](https://crates.io/crates/lofty)): duration, bitrate, sample rate
      and channels, every tag, and embedded cover pictures by type and size
    - Video (MP4, QuickTime, M4V, Matroska, WebM, AVI): duration, dimensions,
      creation date, camera and location where recorded, and an MP4's audio
      track and tags

    JPEG, PNG, GIF, WebP, TIFF, BMP and ICO images open as their picture,
    fitted to the screen and drawn with half-block characters (two pixels to
    a character, in 24-bit color if `COLORTERM` says the terminal has it).
    In a terminal with an image protocol (kitty, Ghostty, iTerm2, WezTerm,
    Konsole, mintty, rio, Warp) the viewer shows them at full resolution
    instead; `LYST_GRAPHICS=off` keeps the half blocks. Not inside tmux or
    screen. `I` switches between the picture and the metadata table. To see such a
    file's bytes instead, give it on standard input: `lyst < photo.jpg`
    shows a hex dump
  - The `=` page describes the table: "R data.frame x: 6 rows × 5 columns",
    "BAM file: 8 alignments, 2 reference sequences". A table too large to
    convert whole (over 256 MB of text) shows its first rows, with a message.
    A file that can't be read this way is shown as it is, with a message
- Hex dump mode, chosen automatically for binary files
- Encodings: UTF-8, **CP437** (real DOS box-drawing and smiley glyphs), Latin-1,
  and 7-bit (strips the high bit, for old WordStar files). Cycle with `E`
- Line numbers (`#`), tab width (`--tabs`), horizontal scroll
- Follow mode (`T` or `-f`) like `tail -f`, which notices when the file is
  rotated, truncated or rewritten and shows the new contents from the start.
  If the file goes missing it keeps waiting for it, like `tail -F`
- Named pipes and process substitution (`lyst <(grep PASS calls.vcf)`) are read
  once, like standard input
- Bookmarks (`m` + letter to set, `'` + letter to jump)
- Multiple files (`[` / `]`), each keeping its own position
- Mouse: wheel scrolls (Shift+wheel or sideways swipe scrolls horizontally); in
  the browser, click selects, double-click opens, right-click goes up. `F9` (or
  `--no-mouse`) hands the mouse back to the terminal for selecting text
- `--classic` for white-on-blue DOS colors
- Settings saved with Ctrl-S or Alt-C, like LIST's cloning (see
  [Settings](#settings))
- Acts like `cat` when stdout isn't a terminal

## Settings

Options you always want can go in a settings file, `config` in lyst's
configuration directory: `$LYST_CONFIG_DIR`, else `$XDG_CONFIG_HOME/lyst`,
else `~/.config/lyst`. It holds command-line options, one per line, with `#`
comments:

```text
# lyst settings
--classic
--tabs=4
--theme Monokai Extended
--no-preprocess
```

They're read before the command line, so options typed there win. Each on/off
option has an opposite for that: `--no-wrap`, `--no-numbers`, `--no-hex`,
`--no-regex`, `--highlight`, `--ansi`, `--mouse`, `--no-classic`, `--no-wide`, `--no-preview`, `--preview-preprocess`,
`--no-hidden`, `--preprocess` and `--ls-colors`. `--no-config` ignores the
file, and a mistake in it is reported with the file's name.

Like LIST's Alt-C "cloning", **Ctrl-S** or **Alt-C**, in the viewer or the
browser, saves the settings in effect as the defaults: wrap, line numbers, tab
width, encoding, regex search, syntax highlighting, mouse, classic colors and
theme, and the browser's sort order, dotfiles, column view and preview pane. Other lines in
the file, comments included, are kept. (On macOS, Alt-C needs the terminal's
Option key set to act as Meta; Ctrl-S always works.)

## Extra syntaxes and themes

`lyst` reads Sublime Text `.sublime-syntax` files from
`~/.config/lyst/syntaxes/` (or `$XDG_CONFIG_HOME/lyst/syntaxes/`, or
`$LYST_CONFIG_DIR/syntaxes/`), including subfolders. User syntaxes take priority
over built-in ones for the same extension. `.tmTheme` files in `themes/` (or
next to the syntaxes) can be chosen with `--theme NAME`.

As in Sublime, a syntax can bring its own color scheme: if `foo.sublime-syntax`
has a `foo.sublime-settings` beside it naming a `"color_scheme"`, files in that
syntax use that theme unless you pass `--theme`. Text the theme doesn't single
out keeps your terminal's colors.

For example, [bioSyntax](https://github.com/bioSyntax/bioSyntax-sublime) (FASTA,
FASTQ, SAM, VCF, BED, GTF, PDB, ...):

```shell
git clone https://github.com/bioSyntax/bioSyntax-sublime ~/.config/lyst/syntaxes/biosyntax
lyst --list-syntaxes     # user syntaxes are marked *, problems are listed
```

Press `h`, `F1` or `?` in the viewer or browser for the full key list, or run
`lyst --help` for the command-line options.
