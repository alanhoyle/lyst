# Changelog

What changed for people using lyst, newest first. Work on tests, builds and
plans is left out. The [reference](docs/reference.md) has the details.

## [0.10.2] - 2026-12-30

### Fixed

- Malformed XLS, XLSB and ODS spreadsheets that could crash lyst or use up memory
  now give an error, and some XLS files that wouldn't open now do.
- Updated a library with known security problems (serde_json: RUSTSEC-2026-0649,
  RUSTSEC-2026-0650 and RUSTSEC-2026-0659).

## [0.10.1] - 2026-12-19

### Fixed

- Images show in kitty when it was started from iTerm2 or another terminal with
  iTerm2's image protocol.

## [0.10.0] - 2026-12-19

### Added

- **Sound:** MP3, FLAC, WAV, Ogg Vorbis and AAC (also in M4A) files show their
  waveform above their metadata, in the viewer and the browser's preview pane.
- Space plays and pauses a sound in the viewer, and the arrow keys move through
  it, as do buttons under the waveform. The macOS and Windows downloads can play.
  The Linux downloads can't: that needs a build with `--features sound`. Sounds
  don't play over SSH.
- While a sound plays, Tab switches between its waveform, a spectrogram and an
  octave-band analyzer. `--sound-view` and `--octave-bands` set them.
- `NOTICE.md`, about third-party licenses, comes with each download.

### Fixed

- Viewing an image no longer hangs in a terminal that doesn't answer when asked
  what it can draw, and keys typed before the answer no longer hide it.

## [0.9.2] - 2026-12-19

### Added

- `-v` shows the version, like `-V` and `--version`.

## [0.9.1] - 2026-12-17

### Fixed

- Finding files in the browser could lose its last results, or show none in a
  small folder.

## [0.9.0] - 2026-12-16

### Added

- Minified JSON and XML are laid out with indentation when opened. `P` switches
  between that and the file as it is. Only line breaks and indentation are added.

### Changed

- JSON and XML files skip the input preprocessor.

## [0.8.0] - 2026-12-16

### Added

- RAR and 7z archives list and open as zip and tar do.
- Comic books (`.cbz`, `.cbr`, `.cb7`, `.cbt`) list their details and preview as
  their cover.
- Pictures inside archives show as pictures. PgDn and PgUp turn to the next and
  previous file, a comic's pages in reading order.
- RTF documents show as text.

### Changed

- Inside an archive, `]` and `[` move through its files, not the files named on
  the command line.

## [0.7.0] - 2026-12-16

### Added

- With the preview pane on, windows at least 125 columns wide also show the
  parent folder, like Finder's column view.
- A folder's size is counted in the background for its preview's title.

### Changed

- Beside the preview, the list shows just names, plus the size or date when
  sorted by it. Left and Right go up and open.
- Without the preview, narrow lists drop permissions, then dates, then sizes.
- Folders no longer show `<DIR>` in the size column.

## [0.6.0] - 2026-12-15

### Added

- `R` in the browser reverses the sort, as does `--reverse-sort`.

## [0.5.1] - 2026-12-15

### Fixed

- On Windows, viewing an image could stall until a key was pressed.

## [0.5.0] - 2026-12-14

### Added

- The viewer shows images at full resolution in kitty, Ghostty, iTerm2, WezTerm
  and other terminals with kitty's or iTerm2's image protocol.
  `LYST_GRAPHICS=off` turns it off.
- bgzip text files of any size, such as a large `.vcf.gz`, open at once and are
  read a block at a time.

### Changed

- Large files show before all their lines are counted, and take much less
  memory.
- Searching, filtering and sorting large files show progress, and Esc stops
  them. Sorting them is faster. At most 5 million rows are sorted, and a filter
  keeps at most 1 GB of lines.
- Text files of 64 MB or more skip the input preprocessor.
- The README is shorter, with the detail in a new reference document.

## [0.4.1] - 2026-12-14

### Fixed

- Malformed spreadsheets could use up memory, crash lyst or never finish
  loading, and some LibreOffice `.ods` files couldn't be read.

## [0.4.0] - 2026-12-12

### Added

- A preview pane in the file browser (`P`, F6 or `--preview`) shows the selected
  file as the viewer would, or a folder's contents, without slowing the list.
  Shift with the arrow and paging keys, or the mouse wheel, scrolls it.
- JPEG, PNG, GIF, WebP, TIFF, BMP and ICO images show as pictures, in the
  preview and the viewer. `I` switches between the picture and its metadata.

## [0.3.7] - 2026-12-10

### Added

- R files compressed with zstd can be read.

### Changed

- Long input in the viewer's prompts is trimmed to fit, as in the browser's.

## [0.3.6] - 2026-12-10

### Fixed

- `=` and `V` no longer hang on a named pipe.
- Follow mode keeps going while a file is briefly missing during log rotation,
  and notices changes in the middle of a file.
- Sorting puts integers and decimals of any size in the right order.
- Searching backward matches `\r`, `\A` and `\b` as searching forward does.

## [0.3.5] - 2026-12-10

Tagged, but its release build failed, so it has no downloads. Its changes are in
0.3.6.

### Fixed

- Follow mode notices a file rewritten at the same size or longer, and no longer
  crashes when a table is replaced by one with fewer columns.
- Named pipes and process substitution no longer hang.
- When lyst's output goes to a file or a pipe, errors such as a full disk are
  reported.
- Large integers sort exactly.
- Pressing `N` repeatedly keeps searching the same way.
- Searching backward finds matches that span lines.

## [0.3.4] - 2026-12-08

### Added

- `K` in the viewer opens a theme picker, showing the file in each theme as you
  choose.

## [0.3.3] - 2026-12-08

### Fixed

- Folders whose entries can't be examined list them and say why, instead of
  looking empty.

## [0.3.2] - 2026-12-01

### Added

- The browser colors names by file type, as `ls` does, from `LS_COLORS` or
  `LSCOLORS`. `--no-ls-colors` turns it off.

## [0.3.1] - 2026-12-01

### Added

- `--list-themes` shows a highlighted line of code beside each built-in theme.

## [0.3.0] - 2026-12-01

### Added

- Images, audio and video show as tables of their metadata: dimensions, EXIF,
  duration, tags and more.

## [0.2.0] - 2026-11-30

### Added

- Excel and OpenDocument spreadsheets, NumPy arrays and saved R objects show as
  tables.
- BAM and BCF files show as SAM and VCF tables.
- gzip, bgzip, bzip2, xz and zstd files open without a preprocessor.
- Table view knows many more bioinformatics formats, including bedGraph, BEDPE,
  PAF, PSL, BLAST, MAF and Matrix Market.
- A settings file, saved with Ctrl-S or Alt-C. `--no-config` skips it.
- `--sort` and `--hidden` for the browser.

### Fixed

- A canceled archive listing or data file could keep running in the background.

## [0.1.0] - 2026-11-27

The first release.

- **Viewer:** files of any size, with LIST-style single keys, wrap, hex, line
  numbers, bookmarks, several files at once, and follow mode (`-f`).
- **Search and filter:** literal or regex search, and `&` to show only matching
  lines.
- **Text:** syntax highlighting with bat's syntaxes and themes or your own, ANSI
  colors, and UTF-8, CP437, Latin-1 and 7-bit encodings.
- **Tables:** CSV, TSV, VCF, BED, GTF, GFF and SAM in aligned columns that can be
  sorted.
- **Archives:** lists zip, tar and tar.gz files, and views the files inside.
- **File browser:** sorting, find by name, tags, disk usage, recent folders and a
  shell.
- **Other programs:** opens files in an editor, a web browser or their default
  application, and works with `LESSOPEN` preprocessors.
- Binaries for Linux, macOS and Windows.

[0.10.2]: https://github.com/alanhoyle/lyst/compare/v0.10.1...v0.10.2
[0.10.1]: https://github.com/alanhoyle/lyst/compare/v0.10.0...v0.10.1
[0.10.0]: https://github.com/alanhoyle/lyst/compare/v0.9.2...v0.10.0
[0.9.2]: https://github.com/alanhoyle/lyst/compare/v0.9.1...v0.9.2
[0.9.1]: https://github.com/alanhoyle/lyst/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/alanhoyle/lyst/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/alanhoyle/lyst/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/alanhoyle/lyst/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/alanhoyle/lyst/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/alanhoyle/lyst/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/alanhoyle/lyst/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/alanhoyle/lyst/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/alanhoyle/lyst/compare/v0.3.7...v0.4.0
[0.3.7]: https://github.com/alanhoyle/lyst/compare/v0.3.6...v0.3.7
[0.3.6]: https://github.com/alanhoyle/lyst/compare/v0.3.5...v0.3.6
[0.3.5]: https://github.com/alanhoyle/lyst/compare/v0.3.4...v0.3.5
[0.3.4]: https://github.com/alanhoyle/lyst/compare/v0.3.3...v0.3.4
[0.3.3]: https://github.com/alanhoyle/lyst/compare/v0.3.2...v0.3.3
[0.3.2]: https://github.com/alanhoyle/lyst/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/alanhoyle/lyst/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/alanhoyle/lyst/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/alanhoyle/lyst/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/alanhoyle/lyst/releases/tag/v0.1.0
