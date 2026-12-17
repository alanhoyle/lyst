# Records demo/lyst.gif. Regenerate from the repository root with:
#
#   cargo build --release && vhs demo/demo.tape
#
# Needs VHS (https://github.com/charmbracelet/vhs): `brew install vhs`.

Output demo/lyst.gif

Require cargo

Set Shell "bash"
Set FontSize 16
Set Width 1200
Set Height 640
Set Padding 16
Set Theme "Catppuccin Mocha"
Set TypingSpeed 80ms
Set PlaybackSpeed 1.0

# Use the freshly built binary, no LESSOPEN preprocessor, and pictures
# drawn with half blocks in 24-bit color (VHS's terminal has no image
# protocol), so the recording looks the same on every machine. The samples are copied to a
# neutral directory so the status bar doesn't show the recorder's own paths, and
# settings are read from (and saved to) an empty folder there, not your own.
Hide
Type "export PATH=$PWD/target/release:$PATH LYST_CONFIG_DIR=/tmp/lyst-demo/config LYST_OPEN= LYST_GRAPHICS=off COLORTERM=truecolor PS1='$ '; rm -rf /tmp/lyst-demo; mkdir /tmp/lyst-demo; cp -R samples /tmp/lyst-demo/; cd /tmp/lyst-demo; gzip samples/variants.vcf; clear"
Enter
Show

# The file browser's wide view: names in columns (F4 switches; VHS can't
# send it safely, so the option starts it).
Type "lyst --wide samples"
Sleep 400ms
Enter
Sleep 2.5s
Type "q"
Sleep 600ms

# File browser
Type "lyst samples"
Sleep 400ms
Enter
Sleep 1.5s
Down
Sleep 400ms
Down
Sleep 600ms

# P shows the selected file beside the list: highlighted code, a table,
# a picture. (An arrow ends the / jump.)
Type "P"
Sleep 1.5s
Type "/peaks.r"
Sleep 2s
Down
Sleep 2s
Down
Sleep 2.5s

# Enter shows the picture full screen; I switches to its metadata (EXIF,
# GPS) and back.
Enter
Sleep 3s
Type "I"
Sleep 2.5s
Type "I"
Sleep 1s
Type "x"
Sleep 800ms
Type "P"
Sleep 800ms

# / then the start of a name jumps to people.csv; Enter opens it as a table.
Type "/peo"
Sleep 800ms
Enter
Sleep 2.5s

# Right selects the age column; > sorts by it (numbers by value). More
# Right scrolls sideways, with the name column pinned.
Right
Sleep 900ms
Type ">"
Sleep 2s
Right
Sleep 700ms
Right
Sleep 700ms
Right
Sleep 1.5s

# Back to the list, then a gzipped VCF, decompressed by lyst itself:
# metadata as plain text, header pinned.
Type "x"
Sleep 800ms
Type "/variants.v"
Sleep 800ms
Enter
Sleep 2.5s
PageDown
Sleep 1.5s

# & shows only matching lines; then sort them by QUAL, highest first.
Type "&"
Sleep 400ms
Type "LowQual"
Sleep 500ms
Enter
Sleep 2s
Right
Sleep 300ms
Right
Sleep 300ms
Right
Sleep 300ms
Right
Sleep 300ms
Right
Sleep 800ms
Type "<"
Sleep 2.2s

# A spreadsheet lists its sheets; Enter opens one as a table.
Type "x"
Sleep 800ms
Type "/study.x"
Sleep 800ms
Enter
Sleep 2s
Enter
Sleep 2.5s
Type "x"
Sleep 1s
Type "x"
Sleep 800ms

# A BAM file shows as a SAM table, read with noodles.
Type "/reads.b"
Sleep 800ms
Enter
Sleep 2.5s
PageDown
Sleep 1.5s

# Syntax highlighting, toggled with S; H shows a hex dump.
Type "x"
Sleep 800ms
Type "/peaks.r"
Sleep 800ms
Enter
Sleep 2.5s
Type "s"
Sleep 1.2s
Type "s"
Sleep 1s
Type "H"
Sleep 2s
Type "H"
Sleep 800ms

# An archive lists its contents; Enter views a file inside, X goes back.
Type "x"
Sleep 800ms
Type "/project.tar."
Sleep 800ms
Enter
Sleep 2.2s
Down
Sleep 300ms
Down
Sleep 300ms
Down
Sleep 300ms
Down
Sleep 300ms
Down
Sleep 300ms
Down
Sleep 900ms
Enter
Sleep 2.5s
Type "x"
Sleep 1.5s

# A comic book previews (P) as its cover, with its details. Enter lists its
# pages; a page shows as a picture, and PgDn turns to the next one (in
# reading order: page10 comes last, though it's first in the archive).
Type "x"
Sleep 800ms
Type "/comic.cb7"
Sleep 800ms
Down
Sleep 500ms
Type "P"
Sleep 3.5s
Enter
Sleep 2.5s
Down
Sleep 300ms
Down
Sleep 600ms
Enter
Sleep 2s
PageDown
Sleep 1.8s
PageDown
Sleep 2s
Type "x"
Sleep 1.2s
Type "x"
Sleep 1s

Type "q"
Sleep 1s

# Sorted by size (F2 cycles the sorts; VHS can't send it, so the option
# starts it), the list beside the preview shows sizes too.
Type "lyst --preview --sort size samples"
Sleep 400ms
Enter
Sleep 3.5s
Type "q"
Sleep 1s

Hide
Type "cd - >/dev/null; rm -rf /tmp/lyst-demo"
Enter
