# lyst

`lyst` is a terminal file viewer and browser inspired by Vernon Buerg's classic
DOS file viewer **LIST.COM**: fast, read-only, and driven by single keys. It
shows text with syntax highlighting, tables, archives, compressed files,
spreadsheets, genomics formats, images and more.

Buerg's LIST.COM was one of my most-used utilities under DOS and Windows. I
looked for replacements over the years. In the absence of finding one, I finally
turned to AI tools to build my own.

> **Note:** lyst is vibe coded: written by
> [Claude Code](https://claude.com/claude-code) from my requests and feedback,
> with an automated test suite, and built and tested on Linux, macOS and
> Windows.

![lyst browsing the sample files: the browser's wide view and preview pane, a picture and its EXIF details, a CSV in table view, sorted; a gzipped VCF filtered and sorted; an Excel workbook's sheet and a BAM file as tables; Rust syntax highlighting and the hex view; then a VCF opened from inside a tar.gz](demo/lyst.gif)

## Install

Download a binary for Linux (x86_64 or arm64, static), macOS (Apple Silicon or
Intel) or Windows from the
[latest release](https://github.com/alanhoyle/lyst/releases/latest), unpack it,
and put `lyst` (or `lyst.exe`) on your `PATH`. `SHA256SUMS` lists each
download's checksum.

The macOS binary isn't signed, so macOS refuses to run it after a browser
download. Clear the quarantine mark with:

```shell
xattr -d com.apple.quarantine lyst
```

Or build it with [Rust](https://rustup.rs) (1.95 or later):

```shell
cargo install --git https://github.com/alanhoyle/lyst
```

## Getting started

```shell
lyst                 # browse the current directory
lyst ~/src           # browse a directory
lyst file.txt other.log
some-command | lyst
```

The keys to start with:

| Key                      | Does                                     |
| ------------------------ | ---------------------------------------- |
| Arrows, PgUp/PgDn        | move                                     |
| Enter                    | open a file or directory                 |
| `F` or `/`               | find (`A` or `n` again)                  |
| `&`                      | show only lines matching a pattern       |
| `←`/`→`, then `<` or `>` | in a table: pick a column and sort by it |
| `h`                      | show help keys                           |
| `X` or Esc               | back; `Q` quits                          |

The [samples](samples/README.md) folder in this repository has small files in
most of the formats lyst reads:

```shell
lyst samples                  # browse: arrows move, Enter views, ← goes up
lyst samples/variants.vcf     # a table: ←/→ pick a column, < or > sort, & filters
lyst samples/project.tar.gz   # an archive: Enter views a file, X returns
```

## What it opens

- **Text and code:** syntax highlighting for about 200 languages, ANSI colors
  (like `less -R`), UTF-8, Latin-1 and DOS's CP437, and a hex view for binary
  files
- **Tables:** CSV and TSV, and genomics formats such as VCF, SAM, BED, GTF and
  PAF, with aligned columns, a pinned header, sorting and filtering
- **Compressed files:** gzip, bgzip, bzip2, xz and zstd, shown as what they
  hold: a `.vcf.gz` opens as a table
- **Archives:** zip, tar (also `.tar.gz` and the like), RAR and 7z list their
  contents; Enter views a file inside. Comic books (`.cbz`, `.cbr`, `.cb7`,
  `.cbt`) preview as their cover, and their pages turn with PgDn
- **Documents:** RTF, shown as its text
- **JSON and XML:** minified files are laid out with indentation; `P` switches
  between that and the file as it is
- **Data files:** spreadsheets (xlsx, xls, xlsb, ods), BAM and BCF (as SAM and
  VCF), NumPy `.npy`/`.npz`, and R `.rds`/`.RData`, as tables
- **Images, audio and video:** pictures drawn in the terminal (full resolution
  in kitty, Ghostty, iTerm2, WezTerm and others), and metadata such as EXIF and
  tags. Sound files show their waveform, and play (on Linux, if built
  [with sound](docs/reference.md#sound))
- **Anything else** that `lesspipe` or another `LESSOPEN` preprocessor can turn
  into text, such as PDFs and Word documents

Large files open at once, and bgzip files of any size are read a block at a
time. Other compressed files are read up to 1 GB.

## What it does

- **File browser** like LIST's opening screen, with a preview pane (three
  columns, like macOS Finder's, in wide windows), find by name, tagging, disk
  usage, recent directories and `ls` colors
- **Viewer** with search (literal or regex), filtering, bookmarks, line numbers,
  wrapping, and follow mode like `tail -f`
- **Hands off** to your editor (`V`), the default application (`O`) or a web
  browser (`W`), and copies the line or file path to the clipboard, over SSH too
- **`=`** shows file information: size, lines, line endings, type, and what a
  data file holds
- **Acts like `cat`** when its output isn't a terminal

## Settings

Options you always want can go in a settings file, `~/.config/lyst/config`, one
command-line option per line:

```text
# lyst settings
--classic
--tabs=4
--theme Monokai Extended
--no-preprocess
```

Options typed on the command line win, and each on/off option has an opposite
(`--no-wrap`, `--ansi`, ...); `lyst --help` lists them. Like LIST's Alt-C
"cloning", **Ctrl-S** or **Alt-C** saves the settings in effect as the defaults.
(On macOS, Alt-C needs the terminal's Option key set to act as Meta.)

## Syntaxes and themes

`K` picks a highlighting theme, shown on your file as you move through them. You
can add Sublime Text syntaxes and themes in `~/.config/lyst/syntaxes/` and
`themes/`. For example,
[bioSyntax](https://github.com/bioSyntax/bioSyntax-sublime) for FASTA, FASTQ,
SAM, VCF, BED, GTF, PDB and more:

```shell
git clone https://github.com/bioSyntax/bioSyntax-sublime ~/.config/lyst/syntaxes/biosyntax
lyst --list-syntaxes     # your syntaxes are marked *, problems are listed
```

## More

- `h`, `F1` or `?` in lyst lists every key; `lyst --help` every option
- [docs/reference.md](docs/reference.md): every format, the limits, environment
  variables, and the files lyst reads and writes
- [CHANGELOG.md](CHANGELOG.md): what each version changed
- [samples/README.md](samples/README.md): the sample files
- [demo/README.md](demo/README.md): recording the demo above

Built with [syntect](https://crates.io/crates/syntect) and
[two-face](https://crates.io/crates/two-face) (bat's syntaxes and themes),
[calamine](https://crates.io/crates/calamine) (spreadsheets),
[noodles](https://github.com/zaeleus/noodles) (BAM and BCF),
[image](https://crates.io/crates/image),
[nom-exif](https://crates.io/crates/nom-exif),
[lofty](https://crates.io/crates/lofty) and
[infer](https://crates.io/crates/infer) (media and file types),
[Symphonia](https://crates.io/crates/symphonia) and
[rodio](https://crates.io/crates/rodio) (sound), and
[crossterm](https://crates.io/crates/crossterm). See [NOTICE.md](NOTICE.md) for
licenses.
