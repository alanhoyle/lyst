# Plan: copy, move and delete in the file browser

Status: **not started** (planned December 2026).

## Problem

LIST PLUS's file menu could copy, move, delete and rename files without
leaving it. lyst's browser can view, edit, open, tag and measure files, but
to copy, move or delete one you have to quit, or start a shell with `#`.
That's the most visible thing LIST had that lyst doesn't (see
[`../list-comparison.md`](../list-comparison.md)).

## Goal

Simple file management from the browser, for the selected file or folder,
or for the tagged files:

- **C** copies to a directory you type (with Tab completion).
- **M** moves to a directory you type.
- **D** (or Delete) deletes, after a yes/no question.

These are the keys LIST used. None of them is taken in the browser now: `R`
is reverse sort, so rename isn't part of this plan (see "Later").

This isn't a two-pane file manager: there's no second listing to copy into,
no queue, and no undo beyond the Trash.

## Where lyst stands

- `Browser` (`src/browser.rs`) has the selection, `tags` (files only, in
  the order tagged), `refresh()` after a change, and flash and error
  messages on the bottom line.
- `goto::DirPrompt` (`src/goto.rs`) is the `J` prompt: a path typed with
  `~` expansion and Tab completion of directories. The copy and move
  prompts reuse it, starting with the current directory filled in.
- `usage::Usage` (`src/usage.rs`) walks a tree on a background thread and
  reports progress that `tick()` redraws. Copying a large folder needs the
  same: a worker thread, counts it updates, and a cancel flag.
- Settings come from the settings file (`settings.rs`), one option per line,
  read before the command line; Ctrl-S rewrites only the options it manages.

## Design

### What a command acts on

The tagged files if there are any, otherwise the selected entry, which may
be a folder (folders can't be tagged today). `..` is never a target. The
prompt says what it will do: `Copy 3 files to: ~/src/lyst/`.

### Copy (C) and move (M)

1. Prompt for the destination directory (`DirPrompt`, starting with the
   current directory). Enter accepts and Esc cancels. A path that isn't an
   existing directory is refused, and nothing is created.
2. Refuse these:
   - copying or moving onto itself (the same directory)
   - moving or copying a folder into itself or below it
3. Run on a worker thread, like `Usage`:
   - **Copy:**
     - Files are copied with `std::fs::copy`, which uses clonefile or
       reflinks where the OS can.
     - Folders are copied recursively.
     - Symbolic links are copied as links, not followed.
     - Modification times and permissions are kept.
   - **Move:**
     - `std::fs::rename` is tried first; it's instant on the same volume.
     - Across volumes (`EXDEV` / `ERROR_NOT_SAME_DEVICE`), it copies, then
       deletes the original only once the copy succeeds.
4. **When the target exists:** ask `Replace notes.md? (y)es (n)o (a)ll
   (s)kip all, Esc stops`. A folder onto a folder isn't merged: it's asked
   about like a file.
5. **Progress:** the bottom line shows `Copying 12 of 40 files, 1.2 GB of
   3.4 GB… Esc stops`.
   - Esc stops after the current file and deletes that file's partial copy.
   - Files already done stay done. The message says how many.
6. **Errors** (permission denied, disk full) don't stop the rest. The end
   message gives a count, and `=`-style detail lists the first few
   failures.
7. **Afterwards:** `refresh()`, keep the selection where it was (or on the
   next entry, after a move), clear the tags, and flash `Copied 3 files to
   ~/backup`.

### Delete (D or Delete)

1. **Ask first:**
   - `Move notes.md to the Trash? (y/n)`
   - for tags: `Move 5 tagged files to the Trash? (y/n)`
   - for a folder: `Move the folder build (1,204 files) to the Trash?
     (y/n)`, using a quick count (capped, like `U`)
2. **Delete to the Trash, never permanently.** That's what Finder,
   Explorer and file managers on Linux do by default, and it's the undo
   this plan otherwise lacks. Where there's no Trash, it refuses with a
   message and doesn't fall back to a permanent delete:
   - a network mount
   - a Linux system with no desktop
3. Afterwards: `refresh()`, select the next entry, and flash `Moved 5 files
   to the Trash`.

### Off unless asked for

lyst stays a viewer by default: C, M and D do nothing unless lyst was
started with `--file-ops`. Put that line in the settings file to have them
always. `--no-file-ops` turns them off again for one run, as each on/off
option has an opposite. Without it, the keys say `Copy, move and delete are
off: start lyst with --file-ops, or add it to the settings file`.

- It's the reverse of LIST, where file changes were on unless the LISTOPT
  read-only option turned them off. Someone who only wants to look at
  files, or is running lyst on a shared machine or in a demo, can't change
  anything by a stray key.
- Ctrl-S doesn't save it, and leaves a `--file-ops` line in the settings
  file as it is. `settings::render` already keeps lines for options it
  doesn't manage, so turning file changes on stays a deliberate edit.
- The browser's help lists C, M and D either way, marked `(with
  --file-ops)`, so they can be found.

### Not in the viewer

The commands live in the browser only. In the viewer, `B` opens the browser
at the file. Deleting the file being viewed from inside the viewer has
awkward edges (the open document, follow mode, `[ ]`) for little gain.

## Steps

1. **Delete to the Trash:** the confirmation prompt, then refresh. It's the
   smallest step and settles the Trash question (below).
2. **Copy and move of single files:** `DirPrompt` reuse, refusals,
   replace questions, synchronous at first.
3. **Background work, folders and tags:** the worker thread, progress,
   Esc, recursive copy, cross-volume move.
4. **`--file-ops`,** help text, `docs/reference.md`, and a README line.
   Step 1 starts with the option, so nothing can change a file without it
   at any point.

Each step is useful alone and gets its own commit.

## Tests

All in temporary directories, never the samples:

- **Copy:**
  - a file
  - a folder with a nested file and a symlink (kept as a link)
  - times and permissions kept
- **Refusals:**
  - copy onto itself
  - folder into its own subfolder
  - a destination that doesn't exist
- **Replace answers:** yes, no, all, skip all, and Esc partway, which
  leaves no partial file.
- **Move:**
  - a rename on the same volume
  - the copy-then-delete path, through an injected "different device"
    error, since CI has one volume
- **Tags:** act on the tagged files, not the selection, and clear
  afterwards.
- **Delete:** goes through a trait so tests use a fake Trash. One test on
  macOS CI uses the real Trash on a temporary file.
- **`--file-ops`:** without it, every command is refused with the message
  and nothing changes; with it, they work; `--no-file-ops` after it on the
  command line wins; Ctrl-S keeps a `--file-ops` line in the settings file.

## Risks

- **Losing data.** Every path that removes something goes through the
  Trash, or through a delete that runs only after the copy it replaces
  succeeded. Partial copies are deleted. Nothing is overwritten without a
  yes.
- **The Trash on each platform.** The `trash` crate covers macOS, Windows
  and freedesktop Linux, but describes itself as unmaintained. Its newest
  release that's at least two weeks old is 5.4.0 (2026-11-17). The
  alternative is lyst's own code:
  - freedesktop's trash spec is a move plus a small `.trashinfo` file
  - macOS needs `NSFileManager trashItemAtURL` (objc2) or `osascript`
  - Windows needs `IFileOperation`

  Decide in step 1.
- **Long copies and the UI.** Copying runs off the UI thread, so the
  browser keeps drawing. Keys other than Esc are ignored until it ends,
  which is simpler than allowing other work alongside it.

## Later (not in this plan)

- **Rename** (LIST's R). It needs another key, since `R` reverses the sort.
  F2 is sort here, though it's rename in Finder and Explorer.
- **New folder.**
- **Tagging folders** too, so a mixed selection can be copied.
- **Changing permissions,** like LIST's attribute command (A).

## Open questions

- Is Trash-only right? Some people want Shift-D for a permanent delete,
  with a stronger warning.
- Should the destination prompt start empty, at the current directory
  (planned), or at the last destination used? The last one is handy when
  filing many files into one place.
