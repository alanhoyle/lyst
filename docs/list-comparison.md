# lyst and LIST compared

lyst is a modern take on Vernon Buerg's LIST, the DOS file viewer. This page
compares the two, feature by feature. LIST's side comes from its manual,
[LIST.DOC](https://github.com/sebras/buerg/blob/master/list/9.6y1/LIST.DOC) (the
copy in the 9.6y1 folder, whose title page says version 9.1, 1983–95). It covers
both plain LIST and LIST PLUS, the version with the file menu.

In the tables, "Same" means lyst does it, maybe with a different key. "Partly"
means part of it, and "No" means lyst doesn't have it.

## Starting and the command line

| LIST                                                   | lyst                                                    |                       |
| ------------------------------------------------------ | ------------------------------------------------------- | --------------------- |
| `LIST file…`, wildcards, up to 16 filespecs            | `lyst file…` (the shell expands wildcards)              | Same                  |
| No file: the file selection menu                       | No file, or a directory: the file browser               | Same                  |
| `/D` menu of only matching files (`*.TXT`)             | `F` finds by name below the folder; `/` jumps by name   | Partly                |
| `/E` start at the end                                  | `-f` follows from the end; `End` or `G`                 | Partly                |
| `/#nnnn` start at a line                               | `-l N`                                                  | Same                  |
| `/Ftext`, `/Ttext` search on startup                   | `-p PATTERN` (searches the first file, not all of them) | Partly                |
| `/S` piped or redirected input                         | `cmd \| lyst`, `lyst -`                                 | Same                  |
| `/W` wrap, `/H` hex, `/J` junk, `/7` `/8` `/*` filters | `-w`, `-x`, `-e`                                        | Same (no junk filter) |
| `/M` `/K` mouse on or off                              | `--mouse`, `--no-mouse`, F9                             | Same                  |
| `/4` 43/50-line mode                                   | Uses the terminal's size                                | Same                  |
| `/B` BIOS output, monitor retrace (snow)               | Not needed in a terminal                                | n/a                   |
| `/V` verify after copy or move                         | No copying yet                                          | No                    |
| `/Q` beeps                                             | lyst doesn't beep                                       | n/a                   |

## Display

| LIST                                                                | lyst                                                                      |        |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------- | ------ |
| Status line: line number, last line, column scroll, file date, name | Status bar: name, `Line x of y`, column, percentage, format, encoding     | Same   |
| `%` percent instead of last line                                    | Shown together                                                            | Same   |
| Alt-R column ruler                                                  | No ruler; `#` shows line numbers                                          | No     |
| Alt-Z toggles line on the bottom                                    | The bottom line shows keys; flags are in the status bar                   | Same   |
| Wrap (`W`), scroll right 10 columns                                 | `w`; Left/Right 8 columns (Shift: 40)                                     | Same   |
| Ctrl-Left/Right scroll fully left or right                          | No                                                                        | No     |
| Hex dump (Alt-H), files up to 4 MB                                  | `H`, any size                                                             | Same   |
| `8` all characters, `7` strip the high bit, `*` WordStar            | `E` cycles UTF-8, CP437, Latin-1, 7-bit                                   | Same   |
| Alt-J junk filter: lone CR is a new line, backspace overstrikes     | CRLF is handled; lone CR and backspace aren't                             | No     |
| Alt-T expand tabs, Ctrl-I tab width                                 | Always expanded; `-t` width                                               | Same   |
| Ctrl-L page break separator lines                                   | No                                                                        | No     |
| Alt-W split screen, two files side by side or stacked               | The browser's preview pane shows a second file beside the list            | Partly |
| Alt-E 25 / 43 / 50 lines                                            | The terminal's size                                                       | n/a    |
| Colors set with F2–F8, saved with Alt-C                             | `--classic` colors, `K` picks a highlighting theme, Ctrl-S or Alt-C saves | Partly |
| Alt-X restores the screen LIST started over                         | lyst always restores the terminal                                         | Same   |

## Moving around

| LIST                                                    | lyst                                                        |           |
| ------------------------------------------------------- | ----------------------------------------------------------- | --------- |
| Arrows, PgUp/PgDn, Home/End, space                      | The same, plus `j k b g G`                                  | Same      |
| Letter keys `D U N T B L R` for down, up, top and so on | `less`/vi keys instead                                      | Different |
| Ctrl-Home or `#` go to a line                           | `L` or `:` (a number, `50%`, or `0x1F00`)                   | Same      |
| `+` / `-` skip a number of lines                        | No                                                          | No        |
| `C` continuous scrolling, `+`/`-` speed                 | No (follow mode `T` scrolls as a file grows)                | No        |
| Ctrl-Y set a bookmark, Alt-Y return (up to 10)          | `m` and a letter sets a mark, `'` and the letter jumps back | Same      |

## Searching

| LIST                                          | lyst                                                                 |           |
| --------------------------------------------- | -------------------------------------------------------------------- | --------- |
| `F` or `\` find, any case                     | `F` or `/`; ignores case unless the pattern has a capital            | Same      |
| `S` or `/` scan, exact case                   | A capital in the pattern makes it exact                              | Partly    |
| Search backward (`` ` `` and `'`)             | `\`                                                                  | Same      |
| `A` or F3 again, F9 previous                  | `A` or `n`, `N`                                                      | Same      |
| `?` wildcard, `&` escape, up to 31 characters | `R` regular expressions; any length                                  | Same      |
| Alt-A continue the search into the next files | No                                                                   | No        |
| Found line highlighted, scrolled into view    | The same                                                             | Same      |
| —                                             | `&` shows only matching (or `!`, non-matching) lines; search history | lyst only |

## Marking, extracting and printing

| LIST                                                         | lyst                                 |        |
| ------------------------------------------------------------ | ------------------------------------ | ------ |
| Alt-M / Alt-B mark a range of lines, Alt-U unmark            | No                                   | No     |
| Alt-D / Alt-O write marked lines to a file (appending)       | `y` copies one line to the clipboard | Partly |
| `P` print as displayed, Ctrl-P print all, Alt-P print marked | No printing                          | No     |
| Ctrl-T telephone dialer                                      | No                                   | No     |

## Several files

| LIST                                                           | lyst                                           |        |
| -------------------------------------------------------------- | ---------------------------------------------- | ------ |
| Up to 32 files; `Q` / Ctrl-PgDn next, `Z` / Ctrl-PgUp previous | `]` and `[`, any number of files               | Same   |
| `1` back to the first file                                     | No                                             | No     |
| Alt-F add more files by filespec                               | `B` opens the browser at the file's folder     | Partly |
| Alt-I add a filename shown on the screen                       | No                                             | No     |
| Alt-V pick from the file menu                                  | `B`, then tag files with Space and press Enter | Same   |
| Line number kept for each file                                 | The same                                       | Same   |

## The file menu (LIST PLUS)

| LIST                                                                       | lyst                                                                            |                        |
| -------------------------------------------------------------------------- | ------------------------------------------------------------------------------- | ---------------------- |
| Directory listing, `..` and folders with arrows, Enter opens               | The same, plus `~`, `-` (back), `J` (go to a path, recent folders)              | Same                   |
| Shift+letter jumps to a name                                               | `/` then the start of the name                                                  | Same                   |
| `1`–`9` names per line; 1-up shows size, date, attributes                  | F4: list with sizes, dates and permissions, or names in columns                 | Same                   |
| Sort by name, extension, date, size, none, descending                      | F2 (name, extension, size, date), `R` reverses                                  | Same                   |
| Statistics line: files, bytes used, bytes free                             | Header: folders, files, total size                                              | Partly (no free space) |
| `*` reread the directory                                                   | F5 or Ctrl-R                                                                    | Same                   |
| **Copy**, **Move**, **Delete**                                             | Not yet; see [`plans/file-operations.md`](plans/file-operations.md)             | No                     |
| **Rename**                                                                 | No                                                                              | No                     |
| **Attributes**: show and change A, S, H, R                                 | Shows Unix permissions and owner; can't change them                             | Partly                 |
| **Edit** with `EDIT`                                                       | `E` or `V` with `$VISUAL` or `$EDITOR`                                          | Same                   |
| **Invoke**: run a .COM, .EXE or .BAT                                       | `O` opens in the default application                                            | Partly                 |
| **Path**: change to any directory                                          | `J` with Tab completion                                                         | Same                   |
| **ViewArc**: archive directories through FV, files through ARCE or PKUNZIP | Built in: zip, tar, RAR, 7z, comics; Enter views a file inside                  | Same                   |
| Read-only option (no Delete or Move)                                       | Planned the other way around: file changes off unless started with `--file-ops` | n/a                    |

## The rest

| LIST                                                 | lyst                                                 |        |
| ---------------------------------------------------- | ---------------------------------------------------- | ------ |
| F1 or `?` help                                       | F1, `?` or `h`                                       | Same   |
| F10 / Esc / `X` exit, leaving or clearing the screen | `Q` quits; Esc and `X` close a file                  | Same   |
| Alt-G shell, `EXIT` to come back                     | `#` in the browser                                   | Same   |
| Alt-C clone settings into LIST.COM                   | Ctrl-S or Alt-C writes a settings file               | Same   |
| Alt-L preload the whole file                         | Huge files open at once; lines are counted as needed | n/a    |
| Alt-S close the file between reads (sharing)         | `T` follow mode rereads a growing or replaced file   | Partly |
| Alt-K keyboard flush, Alt-N screen saving            | Not needed                                           | n/a    |
| Reassigning keys by patching LIST.COM                | No key remapping                                     | No     |

## What lyst adds

None of these were in LIST, or they needed outside programs:

- **Syntax highlighting:** about 200 languages, with themes, and ANSI colors in
  files (like `less -R`).
- **Tables:** CSV, TSV and genomics formats with aligned columns, a pinned
  header, and sorting by a column.
- **Formats LIST needed other programs for, or couldn't open:**
  - compressed files, decompressed: gzip, bgzip, bzip2, xz, zstd
  - data files as tables: spreadsheets, BAM/BCF, NumPy, R
  - RTF as text
  - minified JSON and XML, laid out
  - pictures drawn in the terminal, and media metadata
- **Input preprocessors** (`LESSOPEN`), for PDFs, Word documents and more.
- **Huge files:** gigabytes open at once, and bgzip files are read a block at a
  time.
- **File browser additions:**
  - a preview pane, or Finder-like columns
  - a recursive find
  - disk usage
  - colors by file type (`LS_COLORS`)
  - the mouse
- **Clipboard, editor and apps:** copy a line or a path to the clipboard (it
  works over SSH), and hand off to an editor, the default app or a web browser.
- **Follow mode** (`tail -f`), and acting like `cat` when its output isn't a
  terminal.

## What lyst leaves out

LIST's printer commands, telephone dialer, video modes and DOS memory options
don't apply to a terminal program. What's left, roughly in order of how much it
would add:

1. **Copy, move and delete** in the browser. Planned in
   [`plans/file-operations.md`](plans/file-operations.md).
2. **Rename** in the browser.
3. **Write lines to a file:** marking a range and saving it, LIST's Alt-M/Alt-B
   and Alt-D. lyst copies one line to the clipboard, and `&` can narrow a file
   to matching lines.
4. **Searching on into the next files** (Alt-A, and `/F` across every file
   given).
5. **The junk filter:** lone carriage returns as new lines, and backspace
   overstriking, as in old `man` output.
6. **Smaller things:**
   - skipping a number of lines (`+`/`-`)
   - a column ruler
   - back to the first file (`1`)
   - continuous scrolling
   - Ctrl-Left/Right to scroll fully left or right
