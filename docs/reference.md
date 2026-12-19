# lyst reference

The details behind the [README](../README.md): what lyst recognizes, the limits
you can run into, and the environment variables and files it uses. For keys,
press `h` in lyst; for options, run `lyst --help`.

- [Table view](#table-view)
- [Compressed files](#compressed-files)
- [Archives](#archives)
- [Comic books](#comic-books)
- [Data files](#data-files)
- [RTF documents](#rtf-documents)
- [JSON and XML](#json-and-xml)
- [Images, audio and video](#images-audio-and-video)
- [Sound](#sound)
- [Input preprocessors](#input-preprocessors)
- [Large files](#large-files)
- [Following and pipes](#following-and-pipes)
- [The file browser](#the-file-browser)
- [Limits](#limits)
- [Environment variables](#environment-variables)
- [Files lyst reads and writes](#files-lyst-reads-and-writes)

## Table view

Table view is on automatically for these files, compressed or not:

- `.csv`, `.tsv` and `.tab`
- VCF, SAM, GTF and GFF
- BED, bedGraph, narrowPeak, broadPeak and BEDPE
- PAF (minimap2), PSL (BLAT), BLAST tabular output (`.m8`, `.blast6`,
  `.outfmt6`), FASTA/FASTQ indexes (`.fai`), genePred and refFlat
- MAF mutation annotation files (but not `##maf` multiple alignments)
- Matrix Market `.mtx`, with its line of dimensions pinned at the top
- output files named by their tools: 10x Genomics' `features.tsv`, `genes.tsv`
  and `barcodes.tsv`, featureCounts (recognized by its first line), salmon's
  `quant.sf`, RSEM's `.genes.results`/`.isoforms.results`, and STAR's
  `SJ.out.tab` and `ReadsPerGene.out.tab`

`D` turns it on for any file, guessing the separator: tab, comma, semicolon or
`|`.

How tables are shown:

- **Column names** come from the file's header line or, for formats without one,
  from the format's specification (`QNAME`, `FLAG`, ... in SAM; `qname`, `qlen`,
  ... in PAF). The status bar names the selected column.
- **Metadata lines** are shown as plain text: `##` in VCF, `@` in SAM,
  `track`/`browser` in BED, `psLayout` in PSL, `%` in Matrix Market. The
  `#CHROM` or `#chrom` line is the header.
- **The header row** stays at the top as you scroll, and the first column stays
  in view as you scroll right (`P` toggles that).
- **Wide fields** are cut off at 40 columns with `…`.
- **CSV quoting** is handled within a line, but a quoted field containing a line
  break ends the row there.
- **Sorting** (`<` and `>`) orders numbers by value and text naturally, so
  `chr2` comes before `chr10`. Rows with equal keys keep their order.
- **Filtering** (`&`) keeps the header.

## Compressed files

gzip, bgzip, bzip2, xz and zstd are decompressed by lyst itself, from files,
standard input or inside archives. They're recognized by their contents, not
their names. The codec shows in the status bar and on the `=` page.

- **bgzip** text files on disk, as tabix and bcftools use, are read a block at a
  time, so any size opens at once. The `=` page shows how many blocks.
- **Others** are decompressed into memory before being shown, up to 1 GB; past
  that, the first 1 GB is shown, with a message.
- **What's inside** is shown as it would be uncompressed: `calls.vcf.gz` opens
  as a table, `project.tar.xz` as an archive listing, and `counts.npy.gz` as a
  table.
- **Damaged or truncated** files show as much as can be decompressed.
- **Preprocessors:** decompression comes first, unless the contents are binary
  (a `.pdf.gz`, say); then the preprocessor gets the file, if it takes it.
- **Follow mode** isn't available for compressed files.

## Archives

Zip, RAR and 7z archives, and tar archives, plain or compressed (`.tar.gz`,
`.tar.bz2`, `.tar.xz`, `.tar.zst`), open as a listing like `unzip -l` or
`tar -tvf`: a table of mode and owner (tar), size, compressed size (zip, RAR,
7z), date and name, which can be sorted and filtered. Enter views a file, `X` returns to the listing, and an archive inside
an archive opens as a listing too.

- Only the file chosen is read: in place from a plain tar (instant, any size),
  decompressed on its own from a zip, RAR or 7z (with the files before it in
  a solid RAR or 7z), and from a `.tar.gz` by decompressing up to it, at about
  1 GB of contents a second.
- RAR archives of every version are read (RAR 1.3 to RAR 7), but not
  encrypted files or archives split into volumes; 7z archives compressed with
  LZMA, LZMA2, bzip2 and the usual filters, but not encrypted ones. A damaged
  RAR lists what could be read, with a note.
- Files over 1 GB inside a zip, RAR, 7z or `.tar.gz` aren't opened.
- A picture (JPEG, PNG, GIF, WebP, TIFF, BMP, ICO) opens as one, as an image
  file does. PgDn and PgUp (or Right and Left) show the next and
  previous file without going back to the listing.
- `]` and `[` show the next and previous file in the archive, whatever the
  file: inside an archive they move through its files, not the files named
  on the command line.
- Other compressed tars are decompressed whole when opened.
- Archives are recognized by their contents, not their names, and come before a
  preprocessor.
- Slow listings and opens show progress, and Esc cancels.

## Comic books

Comic books are archives of page images: `.cbz` (zip), `.cbr` (RAR), `.cb7`
(7z) and `.cbt` (tar). A file named so, or any archive holding a
`ComicInfo.xml`, is one.

- The listing's summary gives the number of pages and what `ComicInfo.xml`
  says: series and issue number, title, date, publisher, creators, genre,
  language and summary.
- The preview pane shows the cover (the first page), with the listing under
  it in a tall pane.
- Enter on a page shows it; PgDn and PgUp turn the pages in reading order:
  the images sorted by name with numbers taken as numbers (`page2` before
  `page10`), leaving out what macOS adds (`__MACOSX`, `._` files).

## Data files

These are recognized by their contents and shown as tables. The `=` page
describes what was read ("R data.frame x: 6 rows × 5 columns", "BAM file: 8
alignments, 2 reference sequences"). A file that can't be read this way is shown
as it is, with a message.

- **Spreadsheets** (`.xlsx`, `.xls`, `.xlsb`, `.ods`) list their sheets; Enter
  shows one. Cells show their values (a formula's last result), and dates as
  `2024-03-04`.
- **NumPy** `.npy` arrays, and `.npz` files of them, listed like a workbook. 1-D
  arrays are a column, 2-D arrays rows and columns, and more dimensions a row
  per index. Numbers, booleans, text and datetimes; not pickled objects.
- **R** `.rds` and `.RData` files (gzip, bzip2 or xz compressed, or not): data
  frames and tibbles, matrices and vectors as tables, with factor levels, dates
  and `NA`. Workspaces, lists and S4 objects list their contents; functions and
  environments are only named.
- **BAM and BCF** as the SAM or VCF text they hold, header included, like
  `samtools view -h` or `bcftools view`, so they get table view, sorting and
  filtering. Reading stops after 256 MB of text (about a million short-read
  alignments), with a message. A damaged file shows the records before the
  damage. Region queries using an index aren't supported.

## RTF documents

RTF files (recognized by their contents, `{\rtf`) are shown as their text, as
a word processor shows it: paragraphs as lines, tabs and table cells as tabs.
lyst converts them itself, ahead of any preprocessor.

- Characters are decoded from the document's code page, or its font's (so
  Cyrillic, Greek, Japanese, Chinese and Korean text reads right), and from
  `\u` escapes.
- Font and style tables, pictures, embedded objects, headers and footers,
  footnotes and comments are left out.
- The `=` page shows the title, subject, author, company, keywords, comment
  and dates from the document's information.
- A damaged file shows the text up to the damage; up to 256 MB of text is
  shown.

## JSON and XML

Minified JSON and XML (an API response, an exported config, an SVG all on one
line) are laid out with indentation when they're opened. `P` switches between
that and the file as it is, and lays out any JSON or XML file, minified or not.

- A file counts as minified when its first 64 KB has a line at least 1 KB long
  and fewer than one line break per KB.
- JSON and XML are known by extension (`.json`, `.jsonl`, `.geojson`, `.xml`,
  `.svg`, `.plist`, `.gpx`, `.kml`, `.rss` and others, also compressed) or by
  how the file starts (`{"`, `[{`, `<?xml`, or a tag). HTML isn't laid out.
- Only line breaks and indentation are added. Keys stay in their order, and
  numbers (`1.50e3`), escapes, duplicate keys, comments and text are kept as
  they are. Damaged or cut-off files are laid out as far as they go.
- JSON Lines: each record is laid out on its own, with a blank line between.
- XML: an element holding only text stays on one line; one mixing text and
  elements (a paragraph with emphasis) or with `xml:space="preserve"` is kept
  as it is.
- The status bar says `reformatted`, and the `=` page gives the sizes before
  and after. Search, filters and sorts work on the laid-out text; `P` keeps a
  filter or sort. Follow mode (`T`, `-f`) needs the file as it is.
- JSON and XML files skip the input preprocessor, which may run jq on them.
- Up to 256 MB of laid-out text is shown.

## Images, audio and video

Media files open as a table of their metadata, one row per field under a section
(Image, Exif, GPS, Audio, ID3v2, Video, ...):

- **Images** (JPEG, PNG, GIF, WebP, TIFF, CR2, BMP, HEIF/HEIC, AVIF, JPEG XL,
  PSD, ICO): dimensions, and EXIF such as camera, exposure and date taken, with
  the GPS position in decimal degrees.
- **Audio** (MP3, FLAC, Ogg, Opus, WAV, AIFF, M4A, AAC, APE): duration, bitrate,
  sample rate and channels, every tag, and embedded cover pictures by type and
  size.
- **Video** (MP4, QuickTime, M4V, Matroska, WebM, AVI): duration, dimensions,
  creation date, camera and location where recorded, and an MP4's audio track
  and tags.

JPEG, PNG, GIF, WebP, TIFF, BMP and ICO images open as their picture, fitted to
the screen; `I` switches between the picture and the metadata.

- **Any terminal with color:** drawn with half-block characters, two pixels to a
  character, in 24-bit color where `COLORTERM` is `truecolor` or `24bit`, and in
  256 colors otherwise.
- **Terminals with an image protocol** (kitty, Ghostty, iTerm2, WezTerm,
  Konsole, mintty, rio, Warp): the viewer shows the picture at full resolution.
  Not inside tmux or screen. On Windows only the iTerm2 protocol is used
  (WezTerm, mintty); kitty's isn't asked about. `LYST_GRAPHICS=off` keeps the
  half blocks. The browser's preview pane always uses half blocks.
- To see an image's bytes instead, give it on standard input: `lyst < photo.jpg`
  shows a hex dump.

## Sound

MP3, FLAC, WAV, Ogg Vorbis and AAC (also in M4A) files show their waveform above
their metadata, in the viewer and the browser's preview pane, and play in the
viewer. Other audio files (Opus, AIFF, APE, Apple Lossless) show their metadata
only.

**The waveform** is the whole file from start to end, filling in from the left
as it's read:

- The bright part is the average (RMS) level, the dimmer part the peaks, and red
  marks full scale, where the sound may be clipped. Stereo shows the louder
  channel.
- It needs at least 10 rows and 10 columns of text area, and is always drawn
  with half blocks. In the viewer it takes about three fifths of the
  height, as do the spectrogram and the analyzer; in a preview, a third.

**Playing,** in the viewer:

| Key       | Button           | Does                                                    |
| --------- | ---------------- | ------------------------------------------------------- |
| Space     | `Play` / `Pause` | play or pause                                           |
| `←` / `→` | `« 5s` / `5s »`  | back or on 5 seconds; 30 with Shift. Keys: once playing |
| Home      |                  | back to the start, once playing                         |
| Tab       |                  | while playing: waveform, spectrogram or analyzer        |

Until the sound is played, the arrows and Home work as in any table. Leaving the
file stops it. The buttons are hidden while the mouse is off (`F9`), and some
terminals keep Shift-click for themselves.

- **The spectrogram** shows about the last 10 seconds, scrolling left. Pitch goes
  up, on a log scale from 20 Hz to the highest the file can hold, and color is
  loudness, down to 80 dB below full scale.
- **The analyzer** shows the level in each band, in dB below full scale, with a
  marker that holds each peak for a second, and the overall level at the right.
  It has 31 bands, a third of an octave each, where they fit (about 72 columns),
  or else 10 octaves. `--octave-bands 1` or `3` chooses.
- `--sound-view` sets the view to start with, and Ctrl-S saves the one in use.

**Where it plays:** only on the computer lyst runs on, so not over SSH, where the
sound would come out of the other machine. Space then says why. Inside tmux, lyst
asks tmux how the terminal is attached. mosh can't be told apart from a local
session.

**On Linux,** the downloadable binaries show the waveform but can't play: they're
static, and playing needs the system's ALSA library. To have sound, build lyst
with the `sound` feature:

```shell
sudo apt install libasound2-dev pkg-config   # Fedora: alsa-lib-devel pkgconf-pkg-config
cargo install --locked --git https://github.com/alanhoyle/lyst --features sound
```

## Input preprocessors

lyst runs input preprocessors the way `less` does, from `LYST_OPEN` and
`LYST_CLOSE`, or else `LESSOPEN` and `LESSCLOSE`, so `lesspipe` can show PDFs,
Word documents and more. It supports `|cmd %s`, `||cmd %s`, the `|-`
standard-input forms, and the replacement-file form. The preprocessor's name
appears in the status bar. `--no-preprocess` turns them off.

- Text files of 64 MB or more are shown as they are, without the preprocessor:
  it would pass them through unchanged, but lyst would have to read all of its
  output to know that.
- JSON and XML files skip the preprocessor: lyst lays them out itself.
- If a preprocessor's output is the file itself, or the file with colors added,
  lyst shows the file instead, so it keeps its own highlighting and follow mode.

## Large files

Large files open at once. Their lines are counted while you look, and the status
bar says "Line 1 of ≥ 341559" until that's done. Anything that needs lines not
yet counted (`G`, a line number, a percentage, a search hit, a filter or a sort)
counts as far as it needs to, showing progress after half a second; Esc stops
it. Searching works through the file in pieces the same way.

- A filter keeps up to 1 GB of matching lines; past that it asks you to filter
  more narrowly.
- A sort takes up to 5 million rows; past that, filter first. Removing a filter
  from rows too many to sort shows them in file order.

## Following and pipes

- **Follow mode** (`T`, or `-f` on the command line) works like `tail -f`. It
  notices when the file is rotated, truncated or rewritten, and shows the new
  contents from the start. If the file goes missing, it waits for it, like
  `tail -F`. It isn't available for standard input, compressed files, archives,
  preprocessed files, or while filtered or sorted.
- **Named pipes** and process substitution (`lyst <(grep PASS calls.vcf)`) are
  read once, like standard input.

## The file browser

- **Colors:** names are colored by file type as `ls` colors them: from
  `LS_COLORS` (GNU ls; extensions too, if `dircolors` set them), else `LSCOLORS`
  (BSD and macOS ls), else `ls`'s own defaults. `--no-ls-colors` turns this off,
  and `--classic` keeps DOS colors.
- **The preview pane** (`P` or `F6`, in windows at least 90 columns wide) shows
  the selected file as the viewer does, but reads only as much as a preview
  needs: the first 1 MB of a plain file, the first 4 MB of a compressed one, and
  an archive's first 1,000 entries. Spreadsheets, NumPy and R files over 50 MB
  aren't read, and named pipes and devices aren't opened. Previews are read in
  the background once the selection stops moving; the last few are kept, and F5
  rereads them. A preprocessor gets 5 seconds (`--no-preview-preprocess` skips
  it). Enter views the file from where the preview was scrolled to.
- **Beside the preview**, as in Finder's column view, the list is just names,
  one per line, as wide as they need (at least 20 columns, at most half the
  room), and the preview gets the rest. Sorted by size or date (`F2`), the list
  also shows that column, and the preview gives up the room for it; the bottom line shows the selected
  entry's size, date, permissions and owner. Left goes up and Right opens, and
  `F4`'s names in columns show again with the preview off. A folder is
  previewed as the list shows it, in the same order and colors, and its size
  (the lengths of all the files under it) is counted in the background for the
  title, with `…` until it's done. Moving on stops the count; sizes counted are
  shown again at once, until F5.
- **Three columns:** in windows at least 100 columns wide, the preview pane
  brings a column for the parent folder too, left of the list: the parent
  folder, this folder, and the selected entry. Clicking a folder in the
  parent's column opens it; clicking a file goes up and selects it. While
  finding, the parent's column is left out.
- **Details in narrow lists:** without the preview, names keep room for the
  longest of them, up to 24 columns; past that, the list leaves out
  permissions, then dates, then sizes. When it leaves out dates, the bottom line shows the selected entry's
  size, date, permissions and owner. Dates are as `ls -l` shows them: the time
  for files changed in the last six months, else the year.
- **The shell** (`#`) is `$SHELL`, or `cmd` on Windows, started in the current
  directory with `LYST_SHELL=1` set. Exiting it returns to the browser, which
  rereads the directory.
- **Recent directories** (`J` with nothing typed) are remembered between runs.

## Limits

| What                                      | Limit                  | Past it                           |
| ----------------------------------------- | ---------------------- | --------------------------------- |
| Compressed file, except bgzip text        | 1 GB decompressed      | the first 1 GB, with a message    |
| File inside a zip, RAR, 7z or `.tar.gz`   | 1 GB                   | not opened                        |
| RTF document                              | 256 MB of text         | the start, with a message         |
| Laid-out JSON or XML                      | 256 MB of text         | the start, with a message         |
| BAM or BCF                                | 256 MB of text         | the first records, with a message |
| Data file converted to a table            | 256 MB of text         | the first rows, with a message    |
| Filter                                    | 1 GB of matching lines | refused: filter more narrowly     |
| Sort                                      | 5 million rows         | refused: filter first             |
| Preprocessor, for text files              | under 64 MB            | shown without the preprocessor    |
| Preview of a plain file                   | 1 MB                   | the start                         |
| Preview of a compressed file              | 4 MB                   | the start                         |
| Preview of an archive                     | 1,000 entries          | the first 1,000                   |
| Preview of a spreadsheet, NumPy or R file | 50 MB                  | not read                          |
| Waveform in a preview                     | 200 MB file            | no waveform                       |
| Preview's preprocessor                    | 5 seconds              | stopped, with a message           |

## Environment variables

| Variable                  | Use                                                                                              |
| ------------------------- | ------------------------------------------------------------------------------------------------ |
| `LYST_OPEN`, `LYST_CLOSE` | input preprocessor; take precedence over `LESSOPEN`/`LESSCLOSE`                                  |
| `LESSOPEN`, `LESSCLOSE`   | input preprocessor, as `less` uses them                                                          |
| `LYST_GRAPHICS`           | `off` draws pictures with half blocks even where an image protocol is available                  |
| `COLORTERM`               | `truecolor` or `24bit`: pictures in 24-bit color                                                 |
| `LS_COLORS`, `LSCOLORS`   | the file browser's name colors                                                                   |
| `VISUAL`, `EDITOR`        | the editor for `V` (else `vi`, or Notepad on Windows); may include arguments, like `code --wait` |
| `BROWSER`                 | the web browser for `W` (else the system's default)                                              |
| `SHELL`                   | the shell for `#` in the browser                                                                 |
| `LYST_SHELL`              | set to `1` in that shell                                                                         |
| `LYST_CONFIG_DIR`         | the configuration directory (see below)                                                          |
| `XDG_CONFIG_HOME`         | the configuration directory's parent, if `LYST_CONFIG_DIR` isn't set                             |

## Files lyst reads and writes

lyst writes only two files:

- **Settings**, when you save them (Ctrl-S or Alt-C): `config` in the
  configuration directory, which is `$LYST_CONFIG_DIR`, else
  `$XDG_CONFIG_HOME/lyst`, else `~/.config/lyst`. Other lines in the file,
  comments included, are kept.
- **Recent directories**, for the browser's `J`: `~/.local/state/lyst/dirs`.

It also reads, from the configuration directory:

- `syntaxes/`: Sublime Text `.sublime-syntax` files, in subfolders too. They
  take priority over built-in syntaxes for the same extension. A
  `foo.sublime-settings` beside `foo.sublime-syntax` that names a
  `"color_scheme"` gives files in that syntax that theme, unless you pass
  `--theme`.
- `themes/`, or beside the syntaxes: `.tmTheme` files, chosen with
  `--theme NAME`.

`lyst --list-syntaxes` marks your syntaxes with `*` and lists any problems
loading them.
