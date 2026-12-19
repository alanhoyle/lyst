# Sample files

Small files for trying lyst's table view by hand (`lyst samples/people.csv`).

| File | Shows |
| --- | --- |
| `people.csv` | CSV quoting (`"Paris, France"`, `""hi""`), an empty field, accented text, a field cut off with `…` |
| `scores.tsv` | Plain TSV |
| `variants.vcf` | `##` metadata as plain text, `#CHROM` header pinned as you scroll, 11 columns for ←/→ |
| `peaks.bed` | `track`/`browser` lines, a `#chrom` header |
| `semicolons.txt` | No known extension: press `D` and lyst guesses the `;` separator |
| `inventory.py` | Python syntax highlighting: shebang, docstrings, decorators, f-strings, type hints |
| `peaks.rs` | Rust syntax highlighting: lifetimes, enums, `match`, closures, doc comments, a test module |
| `project.zip`, `project.tar`, `project.tar.gz` | Archive listings: the same small project (some of these files, three directories, a symlink in the tars, and a name longer than a plain tar header holds) |
| `study.xlsx`, `study.ods` | Spreadsheets: two sheets (sample metadata with dates, an empty cell and booleans; gene counts) |
| `samples.rds`, `counts.RData` | Saved R data frames: a factor, a `Date` column, `NA` |
| `reads.sam`, `reads.bam` | SAM alignments (`@` header lines as plain text, tags past the 11 named columns), and the same as BAM |
| `variants.bcf` | `variants.vcf` as BCF |
| `counts.npy`, `study.npz` | NumPy: a float matrix, and five arrays (ints, text, datetimes, booleans, a 3-D array) |
| `photo.jpg` | A JPEG's metadata: EXIF camera, exposure and date fields, and a GPS position |
| `tone.mp3`, `tone.flac` | Audio metadata: duration, sample rate, ID3v2 tags with a cover picture, and Vorbis comments, under a waveform (a thin line: they're quiet, steady tones); Space plays them |
| `clip.mov` | Video metadata: duration, dimensions, creation date and location, and its audio track |
| `comic.cbz`, `comic.cbr`, `comic.cb7`, `comic.cbt` | Comic books (zip, RAR, 7z, tar): the cover in the preview pane, the details from `ComicInfo.xml`, and three pages stored out of order (`page10` first) that PgDn turns in reading order |
| `api.json` | Minified JSON, laid out when opened (`P` shows it as it is): nested objects, `1.20e2`-style numbers kept as written, a `\u` escape, empty arrays and objects |
| `feed.xml` | A minified Atom feed, laid out: a comment, CDATA, and an XHTML paragraph whose text and emphasis stay on one line |
| `notes.rtf` | RTF as text: Windows-1252 and `\u` characters, a Japanese font in Shift-JIS, bullets, a table, a link; its title and author on the `=` page; a picture and a footer left out |

The two source files are real programs that work on the data files here:
`python3 samples/inventory.py` reads `semicolons.txt`, and
`rustc samples/peaks.rs && ./peaks samples/peaks.bed` merges the BED peaks.
Press `S` to toggle highlighting, or try `--theme` with a name from
`lyst --list-themes`.

`gzip -k samples/variants.vcf` (or `bzip2`, `xz`, `zstd`, `bgzip`) makes a
compressed copy, which lyst decompresses itself and shows as a table.

`reads.bam` is `samtools view -b --no-PG -o samples/reads.bam samples/reads.sam`.
`variants.bcf` is written from `variants.vcf` with noodles, by
`cargo test -- --ignored make_sample_bcf` (bcftools isn't needed).

The comic books are written by `cargo test -- --ignored make_sample_comics`,
with the zip, RAR, 7z and tar writers lyst's tests use, from the same three
drawn pages. `notes.rtf`, `api.json` and `feed.xml` are written by hand.

The data files are written by the formats' own Python writers (NumPy, pandas
with openpyxl and odfpy, pyreadr) with `samples/make-data-samples.py`; its
docstring says how to run it.

The media files are written by Pillow (the JPEG's EXIF) and ffmpeg with
`samples/make-media-samples.py`; its docstring says how to run it.
