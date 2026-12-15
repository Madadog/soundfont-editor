# SoundFont Editor

A dirt simple SoundFont editor for **SF2**, **SF3** and **SFZ**, written in Rust
with [egui](https://github.com/emilk/egui). It runs as a desktop app on Linux,
Windows and macOS, and in the browser.

- **Use it in the browser:** <https://madadog.github.io/soundfont-editor/>
- **Download it:** [latest release](https://github.com/Madadog/soundfont-editor/releases/latest)

Everything happens on your machine. The web version does not upload your files
anywhere.

## What it does

- Opens `.sf2`, `.sf3`, `.sfz` (with its samples) and `.zip` archives of any of
  those. Drop files or folders onto the window, or use *File → Open*.
- Saves as SF2 or SF3, and exports SFZ (one `.sfz` per preset plus a `samples`
  folder; a single `.zip` in the browser). So it also works as a converter.
- Opens several SoundFonts at once, each in its own tab. *Split view* puts two
  side by side, and dragging a preset, instrument or sample from one to the
  other copies it across together with everything it needs.
- Edits presets, instruments and samples:
  - names, bank and program numbers, with a warning when two presets share
    the same bank and program;
  - zones with key and velocity ranges, shown as labelled boxes on a key map.
    Click the map to hear a spot, or switch it to *Resize* and drag the edges
    of the zones;
  - every SoundFont generator (tuning, volume and modulation envelopes, filter,
    LFOs, effects sends…) in plain units such as seconds, Hz and dB. Hover
    over any name for a short explanation of what it does;
  - sample root key, fine tune, sample rate and loop points, with a zoomable
    waveform or spectrogram and draggable loop markers. A close-up of the loop
    seam shows the audio before the loop end running into the audio after the
    loop start, so you can see whether the loop will click before you hear it.
- Drag and drop to build things: drop a sample on an instrument to add it as a
  zone, an instrument on a preset, or either one on a row of the zone table to
  swap what that zone plays.
- Builds instruments from audio files: drop WAV, FLAC or Ogg Vorbis files to get
  samples, then *Zones from audio files…* and *Spread across keys*. Root keys
  are taken from the files (`smpl` chunk) or from names like `Piano C#4.wav`.
- Plays what you are editing with a built-in preview synth: use a MIDI
  keyboard, click the piano, use the computer keyboard (`Z S X D C…` and
  `Q 2 W 3 E…`), or press `Space` to play a sample. Held keys light up on the
  key map with a dot at the velocity you hit, and a cursor follows the playback
  through the sample.
- Undo and redo for everything (`Ctrl+Z`, `Ctrl+Shift+Z`).
- Merges SoundFonts with *File → Import*.
- Marks the samples and instruments that no preset can reach, and removes them
  with *Edit → Remove unused…* after showing you the list.

It stays fast with large files: SF3 samples are only decoded when they are
needed, untouched samples are written back as they were, and conversion uses
all CPU cores in the desktop app.

### Things to know

- SoundFont modulators are kept as they are when you open and save a file, but
  they cannot be edited.
- SFZ is a much larger format than SF2. Importing maps the common opcodes
  (ranges, tuning, envelopes, filter, loops, `#include`, `#define`,
  `default_path`…) and tells you about regions it cannot use. Exporting writes
  16 or 24 bit WAV samples.
- SF3 samples are compressed with Ogg Vorbis. The quality can be set in the
  *File* menu.
- MIDI keyboards are picked up as they are plugged in. In the browser, press
  *Connect MIDI* first and allow it when asked; this needs a browser with Web
  MIDI, such as Chrome, Edge or Firefox. Notes, velocity and the sustain pedal
  are used.
- The preview synth is there to check your work. It follows the SoundFont
  rules for zones, tuning, envelopes, loops and the filter, but leaves out
  reverb, chorus and modulators.

## Install

Grab the archive for your system from the
[releases page](https://github.com/Madadog/soundfont-editor/releases/latest)
and unpack it. There is nothing to install.

- **Windows:** run `soundfont-editor.exe`.
- **macOS:** open `SoundFont Editor.app`. The app is not notarized, so the
  first time you need to right click it and choose *Open*.
- **Linux:** run `./soundfont-editor`. It needs ALSA (`libasound2`), which
  nearly every desktop already has, for sound and for MIDI.

You can pass files on the command line, which also makes "Open with" work.
Each SoundFont opens in its own tab:

```sh
soundfont-editor my-font.sf2 another.sf3
```

## Build from source

You need [Rust](https://rustup.rs). On Linux you also need the ALSA headers:

```sh
sudo apt-get install libasound2-dev
```

Then:

```sh
cargo run --release
```

### Web version

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked trunk
trunk serve --release
```

and open <http://127.0.0.1:8080>.

### Command line conversion

The file formats live in a library crate with no UI, and there is a small
converter example built on it:

```sh
cargo run --release --example convert -- input.sf2 output.sf3
cargo run --release --example convert -- input.sfz output.sf2
cargo run --release --example convert -- input.sf3 folder-for-sfz
```

### Tests

```sh
cargo test
```

## Releasing

- The *Release* workflow builds the Linux, Windows and macOS downloads and
  publishes them as a GitHub release. Start it by pushing a tag such as
  `v0.1.0`, or from the *Actions* tab: choose *Release*, *Run workflow*, and
  fill in the version. The tag is then created for you.
- Every push to the default branch runs the *Web version* workflow, which
  publishes the web build on GitHub Pages. This needs a one-time setup: in the
  repository settings under *Pages*, set the source to *GitHub Actions*.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <http://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
