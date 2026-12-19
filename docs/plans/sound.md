# Plan: play sound files, and show their waveform

Status: **all five steps are done** (December 2026). What's left is trying
playback by hand on Windows, and on Linux built with sound.

## Problem

Audio files open as a table of their metadata (duration, sample rate,
tags). You can't hear them without leaving lyst, and the table doesn't show
what's in the sound: silence, clipping, where the loud parts are.

## Goal

- **Play** MP3, FLAC, WAV, Ogg Vorbis and AAC/M4A from the viewer, **only
  when lyst runs on the computer you're sitting at.** Over SSH, the sound
  would come out of the remote machine, so lyst doesn't play it. It says
  why instead, and doesn't offer to send the file anywhere.
- **Show a waveform** above the metadata table: a picture of the whole
  file's loudness from start to end, like an audio editor's overview. It's
  drawn with half blocks, so it works everywhere, over SSH too.
- **During playback,** a playhead moves across the waveform, with the time
  in the status bar. The arrows seek, and so do buttons to click: rewind,
  play/pause and fast forward.
- **Optional views during playback:** a spectrogram, or an octave-band
  analyzer, in place of the waveform, chosen with a key or a setting.
  They're off unless chosen, and only exist while sound is playing, so
  only locally.

## Crates

All three pass the two-week rule:

- **[rodio](https://crates.io/crates/rodio) 0.23.0** (2026-10-11) plays.
  It handles opening the output device, mixing, pause and seeking.
- **[cpal](https://crates.io/crates/cpal) 0.18.2** (2026-08-16) is rodio's
  output layer, for CoreAudio, WASAPI and ALSA.
- **[symphonia](https://crates.io/crates/symphonia) 0.5.x,** the version
  rodio 0.23 uses (`^0.5.5`), decodes in pure Rust. The waveform uses the
  same version, so only one copy is built. 0.6.1 is newer, but would mean
  two copies.
- **[realfft](https://crates.io/crates/realfft) 3.5.1** (2026-10-26), on
  [rustfft](https://crates.io/crates/rustfft) 6.4.1 (2025-09-18), does the
  FFTs for the spectrogram and the analyzer. It's pure Rust, so it's in
  every build.
- Only the decoders needed are turned on: mp3, flac, wav/pcm, vorbis, and
  aac with isomp4.
- **Size added,** measured on an Apple silicon release build (9.46 MB
  before): 1.22 MB for symphonia's decoders, which every build gets, and
  0.27 MB more for rodio and cpal. 1.49 MB in all.
- **symphonia is under the MPL 2.0,** lyst's first such dependency. It can
  be used from MIT code unchanged, but the binaries should come with a
  notice saying where its source is: `NOTICE.md`, which releases include.
- rodio prints a message to stderr when its output is dropped. Turn that off
  with `log_on_drop(false)`, or it lands on lyst's screen.

## Local or remote

lyst plays only when all of these hold:

- **Not over SSH:** none of `SSH_CONNECTION`, `SSH_CLIENT` or `SSH_TTY` is
  set.
- **A default output device exists,** according to cpal. That rules out
  servers, containers and CI, wherever lyst was started.
- **This build has sound** (see Linux, below).

Otherwise the play key flashes the reason:

- `Sound plays only where lyst runs: this is an SSH session`
- `No sound output device`
- `This build of lyst has no sound (see docs/reference.md)`

Nothing else changes: the waveform and the table still show.

Edge cases:
- **tmux:** a tmux session started over SSH and later attached locally (or
  the reverse) keeps its first environment. lyst also checks tmux's own
  `SSH_CONNECTION` (`tmux show-environment`) when `TMUX` is set.
- **mosh:** it sets no SSH variables. This is the one known gap, and
  playing simply goes to the remote machine's device, if it has one.

## Linux and static builds

The Linux release binaries are fully static (musl), and cpal's ALSA
back end links to `libasound`. A static binary can't load the system's
`libasound` either. So:

- **Playback is a Cargo feature,** `sound`:
  - on by default for macOS and Windows (target-specific dependencies, so
    nothing changes for their builds)
  - off by default on Linux

  `cargo install --git https://github.com/alanhoyle/lyst --features sound` on Linux builds it against the
  system's ALSA, which needs `libasound2-dev` or the like.
- **The Linux release binaries have no playback,** and say so when the play
  key is pressed. **The waveform is in every build,** since symphonia is
  pure Rust.
- **cpal can't load `libasound` at run time,** even in a glibc build: its
  `alsa-sys` finds the library with pkg-config when it's built, and links to
  it. A glibc binary with sound wouldn't start at all on a system without
  `libasound.so.2`. So the release gets no Linux build with sound. Turning
  on cpal's PulseAudio or PipeWire back ends doesn't help, as it links to
  ALSA as well.
- **CI** lints and tests the `sound` feature in both Linux jobs, with
  `libasound2-dev` installed.

## In the viewer

An audio file opens as it does now, with the waveform above the metadata
table, where an image's picture would be:

- **The waveform:** for each column, the peak and RMS level of that slice
  of the file, mirrored around a center line. Peaks are drawn in a dimmer
  color, RMS brighter, and clipping (samples at full scale) in red. Stereo
  is shown as one combined line, the loudest of the channels.
- **Always half blocks,** even in kitty, iTerm2 and other terminals that
  can show full-resolution pictures. One column per slice and two rows of
  pixels a character are enough for an overview. It reuses the half-block
  drawing in `src/picture.rs`, and moving the playhead redraws only the
  cells that change.
- **Decoded on a background thread,** with progress, since an hour of FLAC
  takes a few seconds. The waveform fills in from the left as it goes.
  Peaks are kept per small block, so a resize redraws it without decoding
  again.
- **Keys** (only on an audio file's view):
  - `Space`: play or pause. In this view, `Space` doesn't scroll the
    metadata table; PgDn still does.
  - `Left` / `Right` while playing: seek 5 s (Shift: 30 s).
  - `Home`: back to the start.
  - Leaving the file (`X`, `[ ]`, quitting) stops playback.
- **Buttons to click,** in the row under the waveform (blank until now):
  `[ « 5s ]  [ ▶ Play ]  [ 5s » ]`
  - Rewind and fast forward seek 5 s a click, as `Left` and `Right` do, and
    30 s with Shift where the terminal passes it on. The middle one reads
    `Pause` while playing, at the same width, so nothing moves.
  - They do exactly what the keys do, through the same code.
  - They're drawn in plain characters, not emoji like `⏪`, whose width
    differs between terminals.
  - A window too short for the waveform still gets the row of buttons.
  - They're shown only where lyst can play: not over SSH, without a device,
    or in a build without sound. The play key still says why. They're also
    left out of the preview pane, which doesn't play.
  - With the mouse off (`F9` or `--no-mouse`) they're hidden, as clicks
    don't reach lyst. The keys work either way.
- **The status bar** shows `▶ 1:23 / 4:05` while playing, and
  `Paused 1:23 / 4:05` when paused.
- **`Tab` while playing** cycles the view: waveform → spectrogram →
  analyzer → waveform. The one in use when playback stops is the one
  shown next time, and Ctrl-S saves it as the default.

### Spectrogram and analyzer (optional, during playback)

Both are fed by the sound actually being played, not by decoding the file
a second time:

- **A tap:** a small rodio `Source` wrapper copies each sample it hands to
  the output into a lock-free ring of atomics. (Not `rtrb`, as first
  planned: it refuses new samples when it's full, and here the newest should
  replace the oldest.)
- **Each frame:** the drawing side takes the newest 4,096 samples (mono, the
  channels averaged), applies a Hann window and runs a real FFT (realfft).
- **About 30 frames a second, only while playing.** lyst otherwise draws
  only when something changes. Pausing freezes the view, and seeking clears
  it.
- **Latency:** the device's output latency (from cpal) is taken into
  account, so what's shown matches what's heard to within a frame or two.

**The spectrogram**
- Time runs right to left: a new column each frame on the right, scrolling
  left, about the last 10 seconds across the screen.
- Frequency goes up, on a log scale from 20 Hz to the file's highest
  frequency (half its sample rate), with the octaves labelled (`125`, `1k`,
  `8k`) at the left edge.
- Loudness is a color: a perceptual scale (viridis-like) from the theme's
  background to bright yellow, over 80 dB below full scale.
- It's drawn with half blocks, two rows of pixels a character.

**The octave-band analyzer**
- **Bars, one for each band,** like a stereo's display:
  - full octaves: 10 bands, 31.5 Hz to 16 kHz, the ISO centers
  - or third octaves: 31 bands, 20 Hz to 20 kHz, when the window is wide
    enough
- **Each bar** is the band's energy in dB, from the FFT bins between the
  band's edges (center × 2^±½, or ^±⅙ for thirds).
  - The bars use eighth blocks (`▁▂▃▄▅▆▇█`) for smooth heights.
  - They fall back slowly, with a peak marker that holds for a second.
- **The scale:** a dB scale on the left, band labels underneath, and an
  overall level meter (RMS and peak) at the right.

**Why text instead of pictures:** like the waveform, both are drawn as text
(half and eighth blocks), not as pictures through kitty or iTerm2. They
don't need the resolution, and sending a full image 30
times a second is too much for those protocols, and text redraws only the
cells that change.

**Settings:**
- `--sound-view waveform|spectrogram|analyzer` (default `waveform`)
- `--octave-bands 1|3` (default: thirds when they fit)

Both are in the settings file and saved by Ctrl-S, like lyst's other
options.
- **The file browser's preview** shows the waveform too. It doesn't play.
  Playing starts only from the viewer, and stops when you leave it.

## Steps

Each step gets its own commit:

1. **The dependencies (done).** rodio, cpal and symphonia at those versions,
   pinned, with only the decoders needed. Then:
   - the `sound` feature and the Linux arrangement
   - CI on all four jobs
   - the size measured
   - the ALSA loading question answered
2. **The waveform (done,** in `src/waveform.rs`**):** decoding to peak and RMS blocks on a background
   thread, drawn with half blocks above the table, in the viewer and the
   preview. `samples/tone.mp3` and `tone.flac` show it, though only as a
   thin line: they're steady tones at an eighth of full scale. An hour of
   FLAC takes about 3.5 s on an Apple silicon Mac.
3. **Playback (done,** in `src/sound.rs`**):** the local checks, play/pause,
   seek, the buttons, stop on leaving, the status bar, and the messages when
   it can't play.
   - The device and decoder are on their own thread, as rodio's seek waits
     for the device, which may have been unplugged.
   - Seeking past the end finishes the sound; FLAC's decoder fails if
     asked to.
   - About 1% of a CPU while playing, on an Apple silicon Mac.
4. **Optional views (done,** in `src/scope.rs`**):** the tap and ring buffer, the FFT (realfft), the
   spectrogram and the analyzer, `Tab`, and their settings.
   - All three views take about three fifths of the height, so nothing moves
     when the view changes. In a preview the waveform takes a third.
   - The device takes samples in bursts, so a clock works out which is being
     heard, or the views would jerk.
   - 0.25 MB more, and about 2% of a CPU while shown, on an Apple silicon
     Mac.
5. **Docs (done):** the help text, a "Sound" part in `docs/reference.md`'s media
   section (including the Linux feature and the views), and a line in the
   README.

## Tests

- **The waveform:** blocks from a generated tone, so the peaks are known: a
  sine at half scale, silence, a clipped square. Rendering is checked by
  size and color, not pixel by pixel. The samples decode without error.
- **Local or remote:** the checks run against a given environment (SSH
  variables set or not, no device, no feature), so each message is
  tested without real hardware.
- **Spectrogram and analyzer:** pure functions from samples to columns and
  bars, fed generated tones:
  - a 1 kHz sine lands in the 1 kHz band and the right spectrogram row
  - pink noise gives roughly equal bars per octave
  - silence shows nothing
  - the band edges match the ISO centers
- **Buttons:** a click on each does what its key does, a click beside them
  does nothing, and they're absent when lyst can't play, in the preview and
  with the mouse off.
- **Playback:** CI has no sound device, so the player sits behind a small
  trait, and tests use a fake one that records play, pause, seek and stop.
  Real playback is checked by hand on macOS, and once on Windows:
  `LYST_SOUNDS=dir cargo test real_sounds -- --ignored` plays, pauses and
  seeks in each file of a folder of 20-second sounds.

## Risks

- **No device in CI,** and no way to hear it there. The fake player covers
  the logic; ears cover the rest.
- **Linux** users of the release binaries get the waveform but no sound.
  The message and the docs say how to build with it.
- **Long files:** decoding for the waveform reads the whole file. Over a
  slow network mount that's slow, so it runs in the background, can be
  stopped, and isn't done for the browser preview of files over a size
  limit (say 200 MB).
- **CPU and the terminal:** 30 FFTs and redraws a second is light for the
  CPU, but some terminals redraw slowly. Only changed cells are sent, the
  frame rate drops if a frame takes too long, and the views are optional.
- **Odd formats:** whatever symphonia can't decode keeps today's metadata
  table and simply has no waveform or playback.

## Open questions

- Should playback keep going while you browse other files, like a music
  player, or stop on leaving the file (planned)?
- Should video files' sound tracks play too? symphonia reads the audio in
  MP4/MOV, so it's possible, but without the picture it may feel odd.
- Volume keys (`+`/`-`), or leave volume to the system?
- Is `Tab` the right key for cycling the views? It's unused in the viewer
  today.
- Should the spectrogram also be available for the whole file, without
  playing, like the waveform? That would work over SSH too, but means an
  FFT over the whole file in the background.
