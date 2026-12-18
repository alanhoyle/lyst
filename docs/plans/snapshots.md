# Plan: compare a directory with a snapshot, and restore from it

Status: **not started** (planned December 2026). A separate program in this
repository, sharing code with lyst. Its name isn't decided; `snapdiff` is
used here.

## Problem

On a NetApp volume mounted over NFS, every directory has a hidden
`.snapshot/` holding read-only copies of it from earlier times. Finding out
what changed in a directory since one of those, and getting lost files back
with their dates and permissions, means typing long paths and remembering
the right `rsync` flags. NetApp is what this tool is for. Time Machine on a
Mac (local APFS snapshots, and backups on a backup disk) is a secondary
feature, added once the NetApp tool is complete.

## Goal

Point it at a directory, pick a snapshot, and see what's different, then
restore what you choose, with its times, permissions and the other
metadata listed under [Restoring](#restoring) kept. In order of importance:

1. **Missing files:** in the snapshot, but not here now. This is the main
   use: what was deleted, and getting it back.
2. **Changed files:** the size or modification time differs.
3. **New files:** here now, but not in the snapshot. Shown, but never
   touched.
4. **Content:** compared only on request, for one file or a selection.
   Reading both copies over NFS is slow, so it never happens on its own.

**Secondary:** the same for macOS Time Machine (step 7). Nothing before it
depends on it, and the tool is finished and useful without it.

Out of scope: Windows, ZFS, btrfs, and comparing two snapshots with each
other (a later step, if wanted).

## Existing tools

- **`rsync -ani <snapshot>/ <dir>/`** lists what differs without changing
  anything, and `rsync -a` restores while keeping times and permissions. It
  works with any snapshot that appears as a directory. This is the baseline
  to beat. It has no list to browse, no picking, and no way to find the
  snapshots.
- **[httm](https://github.com/kimono-koans/httm)** (Rust, MPL-2.0) is the
  closest existing tool.
  - It browses and restores file versions interactively, and has a
    deleted-files mode (`--deleted`).
  - It supports ZFS, btrfs and NILFS2 snapshots, Restic, and Time Machine.
    Time Machine needs its `equine` helper to mount the backups, with
    `sudo`.
  - It doesn't support NetApp. It's built around one file's versions across
    snapshots, not a whole directory against one snapshot with size and time
    changes. See [Why not modify httm](#why-not-modify-httm).
  - **Try it on the Mac before step 7.** If it covers Time Machine well
    enough, step 7 can be dropped. Use a release, and don't restore with
    master (see below).
- **`tmutil compare`** (macOS) compares Time Machine backups with each
  other or with the disk. It's text output only, and needs root.
- **NetApp SnapDiff** compares two snapshots on the storage system. It's
  meant for backup software, not people at an NFS client.

### Why not modify httm

From reading its source in December 2026 (master at `ecf6ddb`, just after
0.51.1). It wasn't built or run against a NetApp.

**NetApp support alone would be a small patch,** because httm already handles
ZFS and btrfs snapshots on network mounts. It would need to:

- look for `.snapshot`. It checks only for `.zfs/snapshot` and `.snapshots`,
  and only at the mount's root.
- accept `nfs4` as a mount type on Linux. It matches only `nfs`.
- stop requiring a creation time (see Risks). Without one it drops the size
  and modification time too, so different versions look the same.
- map `.snapshot` paths back to live ones. When several files are restored to
  their original places, only ZFS paths are mapped.
- carry on after "permission denied" inside a snapshot, which now ends the
  program.

**The comparison would be a new mode:**

- It has no list of changed and new files, and no summary for each folder.
- `--deleted` combines all snapshots instead of using one.
- A restore to the original place overwrites the file. Its safety snapshot is
  ZFS only.
- Asked for something similar for directories
  ([issue 149](https://github.com/kimono-koans/httm/issues/149)), the author
  called reading everything below a folder "time expensive" and suggested
  existing options. A compare mode might not be accepted, leaving a fork.

**So snapdiff is still its own program.** httm is MPL-2.0 and lyst is MIT: they
can be combined, but copied files stay under the MPL. Borrow ideas, not code.
Patching httm is only worth it for one file's history across all snapshots,
which this plan doesn't cover.

**Don't test restores with that version of master.** Its new atomic swap, added
after 0.51.1, appears to lose data where the swap isn't supported, which
includes NFS and macOS. When the swap fails, it deletes the restored copy, then
the live file, then tries to rename the deleted copy. Not yet reported to the
author.

## Where snapshots are

### NetApp over NFS

- Every directory has a `.snapshot/` directory. `readdir` doesn't list it,
  but `stat` and `open` reach it when the volume's snapshot directory
  access is on, which is the default for NFS.
- Each snapshot is a directory inside it, named for its schedule:
  `hourly.2026-12-16_1305`, `daily.2026-12-16_0010`, `weekly…`, and so on.
  Its contents are the directory as it was.
- So the snapshot of `/proj/a/b` is `/proj/a/b/.snapshot/<name>/`. If that
  directory has none (some setups expose it only at the volume root), walk
  up to the nearest ancestor that has one, and add the rest of the path.
- **The snapshot's time:** the name's date when it has one, else the
  snapshot directory's modification time. Sort newest first.
- **The picker shows what each snapshot would find,** so the right one is
  easy to spot: for each snapshot, how many files and folders are missing
  here, changed and new, at this folder's level only.
  - It's the same one-level comparison as the main screen, without walking
    below. That's one `readdir` and one `lstat` per entry for each
    snapshot.
  - It's counted in the background from the newest snapshot down, with
    `…` until a snapshot is counted. Esc stops it, and picking one stops it
    too.
  - A snapshot taken before this folder existed says so instead of
    counting.
- **When there's nothing to pick,** say which of these it is, since each has
  a different fix:
  - **No `.snapshot`** here or in any folder above, up to the mount point:
    the volume may have no snapshots, or hide the directory
    (`-snapdir-access off`). Ask the storage admin.
  - **`.snapshot` is there but can't be read** (permission denied): name
    the directory.
  - **Snapshots exist, but this folder isn't in the one chosen:** it was
    made after that snapshot was taken. Everything here is new; say so
    instead of listing it all.
  - **A snapshot found above can't be read further down** (a folder on the
    way is unreadable in it): name the folder.

### macOS Time Machine (secondary)

- **Local snapshots:** `tmutil listlocalsnapshots /` lists them, for
  example `com.apple.TimeMachine.2026-12-14-145451.local`. To read one, it
  has to be mounted: `mount_apfs -o rdonly -s <snapshot>
  /System/Volumes/Data <mountpoint>`.
  - Mounting probably needs root. Verify that in step 7; httm's `equine`
    uses `sudo`.
  - The tool would run the mount through `sudo` with a clear prompt, or
    print the command to run.
  - A path such as `/Users/x/proj` lies on the Data volume (macOS joins it
    to `/` with firmlinks), so it's `<mountpoint>/Users/x/proj` in the
    snapshot.
- **Backups on a backup disk:** `tmutil listbackups` gives each backup's
  path when the disk is connected (it needs Full Disk Access). A file is at
  `<backup>/<volume name> - Data/<path on the Data volume>`.
  - On this machine it printed "No machine directory found for host" with
    the disks unplugged. Two local backup disks are set up.

The rest of the program sees only this: a list of `Snapshot { name, time,
root }`, and a function from a live path to its path in a snapshot. NetApp
implements it first. Time Machine is a second implementation, added in step
7 without changing anything else.

## Comparing

- **Walk the live directory and the snapshot's copy of it together,** by
  relative path, with one `lstat` for each entry on each side:
  - Missing: only in the snapshot.
  - New: only here.
  - Changed: the size, modification time or type differs (a file now a
    folder, say).
  - Same: hidden by default.
  - A change in permissions only is listed, but marked minor.
- **What counts as a difference,** exactly:
  - **Modification time** to the nanosecond, as both sides come from the
    same server. If either side's nanoseconds are 0 (a sign of whole-second
    times), only the seconds are compared.
  - **Symlinks:** the link's target text (`readlink`), never what it points
    to. A different target is "changed".
  - **Permissions** are the mode bits. A different owner or group is
    "minor" too. ACLs and extended attributes aren't compared: that's
    extra calls per file over NFS, for a rare change.
  - **Sockets, FIFOs and devices** are listed with their type, and never
    restored.
  - **Hard links:** each path is compared on its own. Links between files
    aren't tracked.
  - **Sparse files:** compared by size like any other file.
- **Display depth and scan depth are separate:**
  - **Display:** one level, the rows of this folder. That's two `readdir`s
    and one `lstat` per entry on each side, so it appears quickly.
  - **Scan:** once this level shows, a background walk goes below it, folder
    by folder, to fill in each folder row's summary (`3 missing, 12
    changed`). Until it reaches a folder, its row shows `…`. Opening a
    folder moves the walk there first.
  - **Esc** stops the walk, leaving the summaries it has. So does leaving
    the folder. `--no-walk` (a setting) stops it from starting at all;
    then a key walks below the folder row the cursor is on.
  - **A key shows every level** as one flat list, walking all of it first.
- **On a background thread,** with progress and Esc, like lyst's `U`
  (`usage.rs`).
- **Stable rows:** rows are keyed by relative path, and so are tags. The
  one-level list is complete before the walk starts, so the walk only
  updates summaries and never adds or moves rows. In the flat list of
  every level, rows are added in walk order and sorted only when the walk
  finishes or on request, so the cursor and tags stay put.
- **Content, on request:** a key compares the selected files byte by byte,
  in the background, and marks each as "same content" or "content differs".
  - The common case is a file with only a new time, which is worth knowing
    before restoring.
  - Other keys open one or both versions in a viewer, or in a diff tool.
    See [Viewing and diffing](#viewing-and-diffing).

## Viewing and diffing

snapdiff has no viewer or diff view of its own. It runs other programs and
takes the terminal back when they exit, as lyst does for the editor.

- **Keys:** view the version here, view the snapshot's, view both, and
  diff. A missing file has only the snapshot's version and a new file only
  the one here, so for those the last two say there's nothing to compare.
- **The viewer,** first match wins:
  1. `--viewer <command>`, on the command line or in the settings file. It
     may have arguments: `--viewer less -R` in the file,
     `--viewer "less -R"` in a shell.
  2. `lyst`, if it's on the `PATH`
  3. `$PAGER`
  4. `less`, then `more`

  lyst comes before `$PAGER` because clusters often set that to `less` for
  everyone, and `less` doesn't decode BAM and other data files by itself.
- **The diff tool:** `--diff-tool <command>`, such as `vimdiff` or `delta`.
  Without one, `diff -u` is piped into the viewer.
- **Order and names:** "view both" passes the version here first, then the
  snapshot's. A diff passes the snapshot's first, so `+` lines are what was
  added since. Paths are absolute, so `.snapshot/<name>/` in one tells them
  apart, and a name starting with `-` is never taken for an option.
- **Switching between two files** is up to the viewer: `[`/`]` in lyst,
  `:n`/`:p` in `less`, `:` in `moor`. A viewer that takes only one file
  still works with the keys that view one version.
- **Running it:** as `edit_command` in lyst's `external.rs` does. The
  setting goes through `sh`, so it can have arguments; the paths are
  passed separately, so their characters are never interpreted.
- **A command that exits at once:** `less -F` (often set in `$LESS`) quits
  if the file fits on one screen, and some diff tools only print. If the
  command ran for less than a second, wait for a key before redrawing.
- **Exit status:** a command that can't be run, or a viewer that fails, is
  reported with the setting to change. `diff` exits with 1 when the files
  differ, so for a diff tool only 2 and above is an error.

## Restoring

- **Select rows** (Space tags, as in lyst's browser), then a key restores
  them to their places here, after a confirmation that lists what will
  happen.
- **A missing file or folder** is copied back, a folder with everything in
  it.
- **A changed file:** asks before replacing it. The current version is
  kept as a backup (below), so a restore can't lose today's work.
- **A folder that exists on both sides** (tagged because things below it
  differ) is merged, never replaced:
  - **Missing entries below it** are copied back. This is the default, and
    the main use.
  - **Changed files below it** are replaced only if the confirmation's
    "also replace N changed files" is chosen, each with its backup.
  - **New files below it are never removed.**
  - **The folder's own times and permissions** aren't changed. Folders the
    restore creates get the snapshot's.
- **The confirmation** lists the counts for each of these before anything
  is copied.
- **What's kept** (the contract, rather than "like `cp -a`"):
  - folders recursively, and symlinks as links (their target text)
  - the modification time, the access time, and the mode bits
  - the owner and group when running as root; otherwise the files belong
    to whoever restores them, as with `cp -a` run by them
  - extended attributes where the file system supports them (on macOS,
    with Finder tags; over NFS 4.2 if the server allows), and ACLs on macOS.
    One that can't be set is a warning, not an error.
  - a folder's times set last, after its contents
- **Not kept,** and said so in `docs/reference.md`: hard links between
  restored files (each becomes its own copy), holes in sparse files, SELinux
  labels, and sockets, FIFOs and devices, which are skipped with a message.
- **Errors** don't stop the rest; the end message counts them.
- Nothing is ever written into a snapshot. They're read-only anyway.

### Replacing a file safely

NFS has no atomic swap of two files, and a backup must never overwrite an
older backup:

1. Copy the snapshot's version to a temporary name beside the file
   (`.name.snapdiff-<random>`), and check that the copy succeeded.
2. **Make the backup by hard-linking** the live file to `name~`. `link`
   fails if the name exists, even over NFS, so nothing is overwritten. If
   `name~` exists, use the next free numbered name, `name.~1~`, `name.~2~`,
   …, as GNU `cp --backup=numbered` does.
3. **Rename the temporary copy over the live name.** The rename is atomic,
   so the live name always holds one whole version, and the old one lives
   on as the backup.
4. **If a step fails, undo the earlier ones:** remove the temporary copy,
   and remove the backup link if it was made. The live file is untouched.

If the file system doesn't allow hard links, the backup is made by
renaming, after checking that the name is free. That leaves a moment
where the live name is missing, and the confirmation says so.

## Settings

snapdiff has its own settings file, separate from lyst's, so the two never
change each other's settings:

- **Where:** `config` in `$SNAPDIFF_CONFIG_DIR`, else
  `$XDG_CONFIG_HOME/snapdiff`, else `~/.config/snapdiff`. This mirrors
  lyst's lookup (`LYST_CONFIG_DIR`, `$XDG_CONFIG_HOME/lyst`), with its own
  names.
- **Format:** the same as lyst's, with one command-line option per line,
  read before the command line, and `--no-config` to ignore it. Ctrl-S
  saves the current settings to it. Parsing and reading are shared with
  lyst as they are. Saving is tied to lyst's own options (`Settings` and
  `MANAGED`), so the part that replaces managed lines and keeps the rest is
  split out, with each program passing its own options.
- **Settings it would hold:**
  - which differences are shown (hide new files, hide permission-only
    changes)
  - whether a restore keeps the replaced version as a backup
  - `--no-walk`: don't walk below the folder on its own
  - the snapshot directory's name, `.snapshot` by default (some NetApp
    setups use `~snapshot`, or a renamed one)
  - colors (`--classic`)
  - `--viewer` and `--diff-tool`
- **lyst's settings:** snapdiff neither reads nor writes them. When the
  viewer is lyst, it's a separate program that reads its own file.

## Shared code with lyst

Little of lyst is needed, perhaps 500 lines (an estimate from reading the
code), so this doesn't wait for the [gyst plan](gyst.md)'s library split.
That split wouldn't provide it anyway: it keeps `app`, `ui` and `browser`,
where the drawing code is, in lyst.

**Shared,** in a small library, `crates/lyst-common`:

- drawing: `Painter`, `Style`, `Theme` and `draw_page` from `app.rs`
- entering and leaving the terminal, from `main.rs`
- text: cutting names to fit, sizes and dates from `browser.rs`,
  permissions from `usage.rs`, and `owners`
- `paths`, and the generic half of `settings.rs`
- running a command on files, from `external.rs`, extended from one path
  to several
- later, `copy` (step 4)

**Not shared:**

- **The file list** (`browser.rs`) is built around previews, find and
  history. snapdiff's rows are differences between two folders.
- **`read_entries`** follows symlinks, skips entries that fail to list, and
  converts names that aren't UTF-8 lossily. The comparison needs `lstat`,
  every error, and exact names.
- **The background walk** (`usage.rs`) only adds up totals. Borrow its
  shape: a thread, shared progress, and stopping when dropped.
- **The viewer** is run as a program.

The repository becomes a Cargo workspace. lyst stays at the top for now,
with `crates/lyst-common` and `crates/snapdiff` below it. The release
builds and packages snapdiff with lyst, but snapdiff works without it.

Copying with metadata is the same code the
[file operations plan](file-operations.md) needs. It's written once, in
`lyst-common`, by whichever plan gets there first.

## Steps

Each step gets its own commit:

1. **`lyst-common`,** holding only what's listed above. lyst behaves exactly
   as before.
2. **snapdiff for NetApp, read-only:**
   - finding `.snapshot`, with each "nothing to pick" message
   - the snapshot picker, with each snapshot's counts for this level
   - the one-level comparison: missing, changed and new
   - the background walk, summaries for folders below, and Esc
   - its own settings file
   - viewing one or both versions, with `--viewer`

   This tests the riskiest assumptions (finding snapshots, NFS speed, the
   comparison rules) on a real NetApp before any code can write a file.
3. **`--diff-tool`,** and comparing content on request.
4. **The `copy` module** with its tests: times, permissions, symlinks,
   folders, extended attributes, and partial copies removed on error.
5. **Restore:** tags, the confirmation, merging folders, and replacing with
   a numbered backup.
6. **Packaging** in the release, a README line, and a section in
   `docs/reference.md`. The NetApp tool is complete here.
7. **Secondary: Time Machine.** Listing local snapshots and backups,
   mounting a local snapshot (and unmounting on exit), and the path mapping.
   Done only if httm doesn't already serve, and only after step 6.

## Tests

- **NetApp:** a fake `.snapshot/` tree in a temporary directory (a real
  one can't be made without the storage system). Cover every kind of
  difference, folders below, and finding the snapshot from a subdirectory
  when only an ancestor has one.
- **Settings:** snapdiff reads and saves only its own file. `--no-config`
  ignores it. Saving keeps lines it doesn't manage, as lyst's does. It
  never touches lyst's file.
- **Time Machine (step 7):** unit tests on the path mapping. Mounting is
  checked by hand on this Mac, which has local snapshots.
- **Viewer and diff tool:**
  - the order they're chosen in, with each one missing in turn
  - paths with spaces, quotes, `$` and a leading `-` arrive unchanged
  - a command with arguments of its own
  - `diff`'s exit status 1 isn't an error, and a command that isn't found is
  - a command that exits at once waits for a key
- **Restore:** missing files come back with their times and modes, a
  replaced file leaves `name~`, a second replace leaves `name.~1~` and
  doesn't touch `name~`, and an error partway leaves no partial file and
  the live file as it was. A merged folder gets its missing files back,
  keeps its new ones, and keeps its changed ones unless asked.
- **Comparison rules:** whole-second times on one side match nanosecond
  times on the other, a symlink with a new target is changed, and a FIFO
  is listed but not restored.
- **Snapshot discovery:** each "nothing to pick" case gives its own
  message.
- **Stable rows:** tags and the cursor stay on the same paths while the
  walk fills in summaries.
- **Unreadable folders:** one on either side is marked unreadable, the rest
  are still compared, and its files aren't listed as missing or new.
- **Content compare:** the same bytes with different times reads "same
  content".

## Risks

- **NFS speed:** a `stat` per file on both sides. That's the reason the
  first level shows before any walk, the walk below can be stopped or
  turned off, and content is compared only on request.
- **Visibility:** some NetApp volumes hide `.snapshot`, or turn off access
  to it. The tool says which case it is (see [NetApp over NFS](#netapp-over-nfs))
  instead of showing "no snapshots".
- **No creation time:** NFSv3 and older Linux clients don't supply one.
  Never require it. A missing creation time must not affect the size and
  modification time comparison.
- **Unreadable folders:** likely on a shared volume. "Permission denied" on
  either side marks that row as unreadable, and the walk carries on. A live
  folder that can't be read must not make its files look missing, nor a
  snapshot folder make them look new.
- **Replacing a file over NFS:** there's no atomic swap of two files. See
  [Replacing a file safely](#replacing-a-file-safely): never remove the
  live file first, and never overwrite a backup.
- **macOS permissions (step 7):** mounting snapshots may need `sudo`, and
  reading backups needs Full Disk Access for the terminal. Both should be
  explained in the tool's messages.
- **`lyst-common`** moves code out of lyst's largest files. Do it in its own
  commit, with no other change.

## Open questions

- Is it read-only unless started with an option, like lyst's `--file-ops`?
  Restoring is the point of this tool, so the plan only asks for a
  confirmation each time. Say if you'd rather have the option.
- When replacing a changed file, should the current version be kept as a
  numbered backup beside it (planned) or moved to the Trash? NFS volumes
  usually have no Trash, so a backup beside it is the safer default.
- A name for it: `snapdiff`, `lyst-snap`, or something else? NetApp already
  has a product called SnapDiff (see [Existing tools](#existing-tools)), so
  `snapdiff` would be confused with it in searches and docs. `lyst-snap`
  avoids that. The name is used throughout this plan only until it's
  decided.
- Should lyst's browser get a key that opens snapdiff on the current
  directory?
