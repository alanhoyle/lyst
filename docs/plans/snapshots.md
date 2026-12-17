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
restore what you choose, with times and permissions kept as `cp -a` keeps
them. In order of importance:

1. **Missing files:** in the snapshot, but not here now. This is the main
   use: what was deleted, and getting it back.
2. **Changed files:** the size or modification time differs.
3. **New files:** here now, but not in the snapshot. Shown, but never
   touched.
4. **Content:** compared only on request, for one file or a selection.
   Reading both copies over NFS is slow, so it never happens on its own.

**Secondary:** the same for macOS Time Machine (step 6). Nothing before it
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
  - Its README doesn't mention NetApp or `.snapshot` directories.
  - It's built around one file's versions across snapshots, not a whole
    directory against one snapshot with size and time changes.
  - **Try it on the Mac before step 6.** If it covers Time Machine well
    enough, step 6 can be dropped.
- **`tmutil compare`** (macOS) compares Time Machine backups with each
  other or with the disk. It's text output only, and needs root.
- **NetApp SnapDiff** compares two snapshots on the storage system. It's
  meant for backup software, not people at an NFS client.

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

### macOS Time Machine (secondary)

- **Local snapshots:** `tmutil listlocalsnapshots /` lists them, for
  example `com.apple.TimeMachine.2026-12-14-145451.local`. To read one, it
  has to be mounted: `mount_apfs -o rdonly -s <snapshot>
  /System/Volumes/Data <mountpoint>`.
  - Mounting probably needs root. Verify that in step 6; httm's `equine`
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
6 without changing anything else.

## Comparing

- **Walk the live directory and the snapshot's copy of it together,** by
  relative path, with one `lstat` for each entry on each side:
  - Missing: only in the snapshot.
  - New: only here.
  - Changed: the size, modification time or type differs (a file now a
    folder, say).
  - Same: hidden by default.
  - A change in permissions only is listed, but marked minor.
- **One level by default,** with folder rows summarizing what's below
  them (`3 missing, 12 changed`) once the background walk reaches them.
  Pressing a key walks the whole tree.
- **On a background thread,** with progress and Esc, like lyst's `U`
  (`usage.rs`). Results appear as they come, since NFS directories can be
  slow.
- **Content, on request:** a key compares the selected files byte by byte,
  in the background, and marks each as "same content" or "content differs".
  - The common case is a file with only a new time, which is worth knowing
    before restoring.
  - Another key opens both versions in lyst's viewer, `[`/`]` switching
    between them. A line-by-line diff view is later work.

## Restoring

- **Select rows** (Space tags, as in lyst's browser), then a key restores
  them to their places here, after a confirmation that lists what will
  happen.
- **Missing files and folders** are copied back.
- **A changed file:** asks before replacing it. The current version is
  kept beside it as `name~` (or moved to the Trash; see the open
  questions), so a restore can't lose today's work.
- **Copied "like `cp -a`":**
  - folders recursively
  - symlinks as links
  - the modification time, the access time, and the permissions
  - the owner and group when running as root
  - extended attributes and ACLs on macOS, where they hold Finder tags and
    more
  - a folder's times set last, after its contents
- **Errors** don't stop the rest; the end message counts them.
- Nothing is ever written into a snapshot. They're read-only anyway.

## Settings

snapdiff has its own settings file, separate from lyst's, so the two never
change each other's settings:

- **Where:** `config` in `$SNAPDIFF_CONFIG_DIR`, else
  `$XDG_CONFIG_HOME/snapdiff`, else `~/.config/snapdiff`. This mirrors
  lyst's lookup (`LYST_CONFIG_DIR`, `$XDG_CONFIG_HOME/lyst`), with its own
  names.
- **Format:** the same as lyst's, with one command-line option per line,
  read before the command line, and `--no-config` to ignore it. Ctrl-S
  saves the current settings to it. The parsing and saving code in
  `settings.rs` is shared, but each program has its own options and file.
- **Settings it would hold:**
  - which differences are shown (hide new files, hide permission-only
    changes)
  - whether a restore keeps the replaced version as `name~`
  - the snapshot directory's name, `.snapshot` by default (some NetApp
    setups use `~snapshot`, or a renamed one)
  - colors (`--classic`)
- **The viewer:** when snapdiff opens a file in lyst's viewer, the viewer
  uses lyst's own viewer settings (wrap, theme, encoding) from lyst's file.
  It only reads them; snapdiff never writes lyst's file.

## Shared code with lyst

The tool reuses lyst's terminal drawing, file list, prompts, settings code
and viewer. Copying with metadata is the same code the
[file operations plan](file-operations.md) needs. So:

1. **Make lyst a library plus a binary.** Move the modules into `src/lib.rs`
   (the crate becomes a `lib` with `pub` modules) and keep `src/main.rs`
   as the lyst binary. This is mechanical, but touches every `mod` line.
2. **Add the second binary** as `src/bin/snapdiff.rs` in the same package,
   or as a workspace member if its dependencies grow. One package keeps
   CI and the release simple: the release packages both binaries.
3. **A shared `copy` module** for copying with metadata, written once and
   tested once, used by both the browser's C/M and snapdiff's restore.

## Steps

Each step gets its own commit:

1. **The library split, and the `copy` module** with its tests (times,
   permissions, symlinks, folders, partial copies removed on error).
2. **snapdiff for NetApp, read-only:**
   - finding `.snapshot`
   - the snapshot picker
   - the one-level comparison: missing, changed and new
   - summaries for folders below
   - Esc
   - its own settings file
3. **Restore:** tags, confirmation, `copy`, replacing with the old version
   kept.
4. **Content compare on request,** and opening both versions in the viewer.
5. **Packaging** in the release, a README line, and a section in
   `docs/reference.md`. The NetApp tool is complete here.
6. **Secondary: Time Machine.** Listing local snapshots and backups,
   mounting a local snapshot (and unmounting on exit), and the path mapping.
   Done only if httm doesn't already serve, and only after step 5.

## Tests

- **NetApp:** a fake `.snapshot/` tree in a temporary directory (a real
  one can't be made without the storage system). Cover every kind of
  difference, folders below, and finding the snapshot from a subdirectory
  when only an ancestor has one.
- **Settings:** snapdiff reads and saves only its own file. `--no-config`
  ignores it. Saving keeps lines it doesn't manage, as lyst's does. It
  never touches lyst's file.
- **Time Machine (step 6):** unit tests on the path mapping. Mounting is
  checked by hand on this Mac, which has local snapshots.
- **Restore:** missing files come back with their times and modes, a
  replaced file leaves `name~`, and an error partway leaves no partial
  file.
- **Content compare:** the same bytes with different times reads "same
  content".

## Risks

- **NFS speed:** a `stat` per file on both sides. That's the reason for one
  level at first, the background walk, and content only on request.
- **Visibility:** some NetApp volumes hide `.snapshot`, or turn off access
  to it. The tool says so clearly instead of showing "no snapshots".
- **macOS permissions (step 6):** mounting snapshots may need `sudo`, and
  reading backups needs Full Disk Access for the terminal. Both should be
  explained in the tool's messages.
- **The library split** churns every lyst module once. Do it in its own
  commit, with no other change.

## Open questions

- Is it read-only unless started with an option, like lyst's `--file-ops`?
  Restoring is the point of this tool, so the plan only asks for a
  confirmation each time. Say if you'd rather have the option.
- When replacing a changed file, should the current version be kept as
  `name~` (planned) or moved to the Trash?
- A name for it: `snapdiff`, `lyst-snap`, or something else?
- Should lyst's browser get a key that opens snapdiff on the current
  directory?
