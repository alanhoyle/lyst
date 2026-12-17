# Plan: plain gzip files over 1 GB

Huge files are otherwise done (December 2026): plain files are memory-mapped
with a sparse line index counted in pieces, bgzip files are read a block at
a time at any size, filtering streams, and sorts are capped at 5 million
rows (sorting big files isn't expected). Text files of 64 MB or more skip
the input preprocessor.

What's left is optional: plain gzip (and bzip2, xz, zstd) has no blocks, so
it can't be read from the middle. Today it's decompressed into memory, up to
1 GB, and anything past that isn't shown. Options, simplest first:

- **(a) Today's behavior.** Fine for most files; keep it as the default.
- **(b) Temporary file.** Decompress to a temporary file and memory-map it,
  after checking free disk space, deleting it on exit.
- **(c) zran-style resume points.** One background pass that saves a resume
  point (bit offset plus a 32 KB window) every ~16 MB of output, about
  80 MB of memory for 40 GB. It needs inflate state that `flate2` doesn't
  expose, so it's research rather than a plan.

Genomics files are usually bgzip, which already works, so this matters only
for plain `.gz` files over 1 GB.
