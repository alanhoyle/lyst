# Plan: a simpler README

Status: **done** (December 2026, branch `simplify-readme`). The README is
149 lines, not 130: the key table and code blocks take more lines than
prose. The detail is in `docs/reference.md`, and two facts that had no home
(follow mode's handling of rotated files, and named pipes) were added
there. The help's "see the README" points at the reference.

## Problem

The README is 343 lines, and 220 of them are one Features list. That list
mixes what lyst does with how it does it, and with numbers only a
maintainer needs:

- **Internals:** "the start of every 1,024th line", "8 MB at a time",
  "first 16 MB of lines are counted", memory-mapping, OSC 52, "drawn with
  half-block characters, two pixels to a character".
- **Limits and thresholds:** the preview's 1 MB / 4 MB / 1,000 entries /
  50 MB / 5 seconds, 64 MB for skipping the preprocessor, 256 MB of BAM
  text, 1 GB of decompressed data, "about 1 GB of contents a second".
- **Lookup rules:** `LS_COLORS`, then `LSCOLORS`, then `ls`'s defaults;
  `$LYST_CONFIG_DIR`, then `$XDG_CONFIG_HOME/lyst`, then `~/.config/lyst`;
  which env var wins over which.
- **Keys**, scattered through the bullets, though `h` lists them all.
- **Crate credits inline** (calamine, noodles, nom-exif, lofty, image,
  infer) in the middle of sentences about features.
- **Roadmap notes** ("plans reading them in pieces", "aren't supported
  (yet)").

A reader can't easily answer "what is this, and will it open my file?".

## Principles

The README answers five questions, in this order:

1. What is lyst? A few lines, plus the demo GIF.
2. How do I install it?
3. How do I start? The commands, and the handful of keys you need first.
4. What can it open and do? Short groups, one line per item.
5. Where's the rest? `h`, `--help`, the reference document, settings.

It leaves out:

- how things work inside
- exact sizes and limits, except where they change what the user sees
  (keep "compressed files: the first 1 GB")
- keys beyond the essentials
- plans for the future

Target: about 130 lines.

## Proposed outline

```
# lyst
  2–3 sentences: a LIST.COM-style pager and file browser for the terminal;
  tables, archives, compressed and scientific data files; read-only.
  Demo GIF. The vibe-coded note, shortened to two lines.

## Install          (as now, slightly shorter)

## Getting started
  lyst / lyst dir / lyst file / cmd | lyst, then a small table of the
  first keys:
    arrows, PgUp/PgDn   move         F or /   find
    Enter               open         &        filter lines
    h                   all keys     X / Q    back / quit
  "Try it" on samples/ folded in here (3 commands).

## What it opens
  - Text and code: syntax highlighting (~200 languages), ANSI colors,
    encodings including CP437, hex view for binary files
  - Tables: CSV/TSV and bioinformatics formats (VCF, SAM, BED, GTF, ...),
    with sort and filter. The full format list moves to the reference
  - Compressed files and archives: gzip, bgzip, bzip2, xz, zstd; zip and
    tar, browsed like folders
  - Data files: spreadsheets, BAM/BCF, NumPy, R
  - Images and media: pictures (full resolution in kitty, iTerm2, WezTerm
    and others), metadata for images, audio and video
  - Anything else through lesspipe (LESSOPEN)

## What it does
  - File browser with preview pane, find, tags, disk usage
  - Search (literal or regex), filter, bookmarks, follow mode (tail -f)
  - Large files open at once
  - Open in editor / default app / web browser; copy line or path
  - Acts like cat when piped

## Settings          (keep the example file; cut the list of --no-*
                      options to one sentence pointing at --help)

## Syntaxes and themes  (shorten; keep the bioSyntax example)

## More
  - h in lyst, lyst --help
  - docs/reference.md: formats, limits, environment variables
  - samples/README.md
  - Built with: syntect/two-face, calamine, noodles, image, lofty,
    nom-exif, infer, viuer ... (one line each, credits in one place)
```

## Where the detail goes

| Kind of detail | Goes to |
|---|---|
| Every key | in-app help (`h`); already complete |
| Every option | `lyst --help`; already complete |
| Table formats in full, limits users can hit (1 GB decompressed, BAM 256 MB, preview sizes), environment variables (`LYST_OPEN`, `LYST_GRAPHICS`, `LYST_CONFIG_DIR`, `LS_COLORS` order, `COLORTERM`), archive behavior | new `docs/reference.md` |
| How it works (line index, pieces, mmap, half blocks, OSC 52) | code comments; `docs/plans/` |
| Crate credits | one "Built with" list |
| Recording the demo | `demo/README.md` |
| Roadmap | `docs/plans/` |

The in-app help says "see the README" for the table formats. It should
point at the reference instead.

## Steps

1. **Inventory.** Go through every README bullet and tag each sentence:
   *keep* (in a short form), *reference*, *help/--help* (already there),
   or *drop* (internals). Check each *help/--help* item really is in `h`
   or `--help` before dropping it.
2. **Write `docs/reference.md`** from the *reference* items, grouped:
   formats, limits, environment variables, files lyst writes.
3. **Rewrite the README** to the outline above.
4. **Small follow-ups:**
   - change the help text's "see the README" to the reference
   - move the VHS note to `demo/README.md`
   - check the `#settings` anchor and other links
5. **Review:** read it cold, as someone deciding whether to install lyst.

## Order and branch

Do this after `large-files` is merged, on its own branch. That branch
rewrote the README's large-files bullet, so doing it now would conflict.
It's one commit for the reference document and one for the README.

## Decisions (December 2026)

- **A reference document:** the detail moves to `docs/reference.md`
  rather than being dropped.
- **A short key table** stays in the README's Getting started section.
- **The vibe-coded note** stays at the top.
