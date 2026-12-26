<p align="center">
  <img src="packaging/icons/audiostrada.svg" width="96" height="96" alt="AudioStrada logo">
</p>

<h1 align="center">AudioStrada</h1>

<p align="center"><strong>From the first take to the final mix. Faster.</strong></p>

<p align="center">
  <a href="https://github.com/audiostrada/audiostrada/actions/workflows/ci.yml"><img src="https://github.com/audiostrada/audiostrada/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="License: GPL-3.0-or-later"></a>
  <img src="https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%20%7C%20macOS-555" alt="Platforms: Linux, Windows, macOS">
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/rust-1.99-orange?logo=rust" alt="Rust 1.99"></a>
</p>

<p align="center">
  <a href="https://audiostrada.com">Website</a> ·
  <a href="https://audiostrada.com/download">Download</a> ·
  <a href="https://audiostrada.com/manual/">Manual</a> ·
  <a href="https://github.com/audiostrada/audiostrada/discussions">Discussions</a>
</p>

![AudioStrada: timeline, mixer and console](docs/images/session.webp)

AudioStrada is a complete audio workstation for Linux, Windows and macOS. It opens instantly,
runs at low latency and records in 32-bit float up to 192 kHz, with a mixing console, pro
effects, a guitar amp and your plugins built in. It is free software, under the GNU GPL.

AudioStrada is in active development: features land quickly, and some rough edges remain.

## Features

- **Recording**: punch-in, loop recording with every pass on its own take lane, comping,
  playlists, metronome with a count-in that clicks even from the first bar, pre-roll, input latency compensation, a monitoring mode per track and a low-latency mode to play through the effects.
- **Editing**: Smart Tool, fades and crossfades, clip gain, Slip, Shuffle and Grid modes, time
  ranges, markers, tempo and time signature changes on their own lane, time-stretch and
  transpose, clips matched to the project tempo. An audio
  editor finds silences, breaths, sibilants, clicks and clipping and lets you retouch them
  with the mouse, right on the waveform, every retouch dosable and undoable, another track
  drawn under the clip to line them up.
- **Express Mix**: a pre-mix of the whole song in one click. Each track's instrument is found
  from its name and its sound, then cleaned up (rumble, resonances, plosives, sibilance, bleed)
  and brought to its instrument's tone; a style (Transparent, Warm, Clean, Punchy, Big) brings
  its console color, the faders can move toward a balanced mix, and reverbs and echo come from
  four ambiences. Everything stays as ordinary inserts, sends and buses, at the same loudness.
- **Mixing**: a console with a channel strip on every track (filters, gate, compressor, EQ and
  drive, in any order), effects and sends on every strip, buses made from the selection in one
  click and folded from the mixer, groups, VCAs, snapshots, sidechain, monitor effects and a
  loudness meter. Console colors (British Bright, British Warm, American Punch, Nashville) on
  the tracks and in the summing of the buses, with gain staging in one click. A compact mode
  with narrow strips, instrument icons recognized from the track names, a switch and the
  latency on every insert, Replace to swap an effect in place.
  Automation with bendable curves drawn, moved and selected point by point or freehand, and Read,
  Touch, Latch, Write and Trim modes. Track freeze.
- **Rack**: a track's whole chain as modules, from the channel strip to the last effect, with
  parallel chains drawn as the signal flows (New York compression, parallel saturation, reverb
  blends), latency compensated between the branches.
- **Effects**, each with its own editor, factory presets you can hear before choosing, A/B and
  loudness matching: Strada-Master and Strada-Vocals (mastering and vocal chains behind a few
  big knobs, with an assistant that listens and sets them), Strada-EQ and Strada-Tube EQ,
  Strada-Comp (Clean, Bus, Opto, FET), Strada-MB-Comp, Strada-Channel, Strada-Gate,
  Strada-Limit, Strada-Max (true peak), Strada-Transient, Strada-DeEss, Strada-Trigger,
  Strada-Correct (pitch correction), Strada-Pitch (pitch shifter), Strada-Doubler, Strada-Verb,
  Strada-Delay, Strada-Chorus, Strada-Flanger, Strada-Phaser, Strada-Rotary, Strada-Mod
  (tremolo, auto-pan), Strada-Drive, Strada-Tape, Strada-Filter, Strada-Wide (stereo imager),
  Strada-Utility, Strada-Scope (analyzer), Strada-Tuner and a hardware insert for external gear,
  delay compensated. Strada-Verb lets you drag how long each frequency rings on the spectrum,
  Strada-Delay draws its echoes on the tempo grid, Strada-Drive goes from a touch of color to
  fuzz.
- **Guitar**: Strada-Amp, with 16 built-in models, 21 pedals and cabinet impulse responses,
  which also runs Neural Amp Modeler captures from your library or TONE3000.
- **MIDI**: Strada-Synth (MPE, wavetables, drag-and-drop modulation), Strada-Drums, six
  modeled keyboards, without samples, most of them tuned against measurements of software
  instruments (Strada-Tines and Strada-Reed electric pianos,
  Strada-EP80 electric grand, Strada-Tonewheel organ with its rotary speaker, Strada-FM Keys,
  Strada-Mallets), Strada-808 (sub bass with glide), Strada-Grain (granular, from a file, its
  own sounds or a track it listens to), plugin instruments, a piano roll with scale folding,
  chords and a chord track, ghost notes, velocity, probability and MPE lanes, MIDI devices,
  overdub, MIDI learn, control surfaces with motorized faders (Mackie Control, experimental),
  `.mid` import and export, MIDI clock and timecode sent or followed, Ableton Link.
- **Plugins**: CLAP, VST3, VST2 and LV2 with their own windows, each plugin in its own process so a
  crashing plugin cannot take the session with it; the separate outputs of an instrument each on
  their own mixer strip.
- **Export**: WAV, FLAC, MP3 and Opus, dither, peak or LUFS normalization, stems and a render
  queue.
- **Other DAWs**: DAWproject import and export (Bitwig Studio, Studio One, Cubase…), Reaper
  project import.
- **Workflow**: project and track templates, autosave, crash recovery and project versions, a
  dockable workspace with detachable panels, full screen on every window, themes, a command
  palette, and editable shortcuts with AudioStrada, Pro Tools, Logic and Reaper presets.
- **AI assistants**: Claude, Cursor or Gemini can drive AudioStrada through the Model Context
  Protocol, from the robot button.

| | |
|:-:|:-:|
| ![Mixer](docs/images/mixer-window.webp) | ![Express Mix](docs/images/express-mix.webp) |
| Mixer | Express Mix |
| ![Channel strip](docs/images/channel-strip.webp) | ![Piano roll](docs/images/piano.webp) |
| Effect editors | Piano roll |

## Get AudioStrada

**Official builds.** Signed installers for Linux (`.deb`, `.rpm`, AppImage), Windows and macOS
are on [audiostrada.com](https://audiostrada.com/download); the Linux packages also add
AudioStrada's APT or RPM repository, for updates. They are free to try: without a
license, the sound drops out briefly every 10 minutes after the first 20. A license removes the
dropouts, brings a year of updates, renewed automatically each year, and funds the development;
every version you receive stays yours.

**From source.** The same software with no limit at all. On Debian or Ubuntu, with
Rust from [rustup](https://rustup.rs) (the distribution's own is too old):

```sh
sudo apt install curl git build-essential cmake libpipewire-0.3-dev libspa-0.2-dev libclang-dev libasound2-dev libjack-jackd2-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
git clone https://github.com/audiostrada/audiostrada.git
cd audiostrada
cargo run --release -p audiostrada-app
```

Other Linux distributions, Windows, macOS and packages: see [docs/building.md](docs/building.md).

## Audio backends

| Platform | Backends (auto-detection order) |
|---|---|
| Linux | PipeWire (native), JACK, ALSA |
| Windows | WASAPI (shared, low-latency engine periods when available), ASIO |
| macOS | CoreAudio |

A `dummy` backend without hardware is always available for tests.

## Projects

A project is a folder holding `Name.strada`, the imported media (`Audio Files/`) and peak caches
(`Peaks/`). Projects are autosaved every 30 s; after a crash, AudioStrada offers to recover
unsaved work. Supported audio formats: WAV, AIFF, FLAC, MP3, Ogg Vorbis, CAF and ALAC, resampled
to the session rate when loaded.

<details>
<summary><strong>Command line</strong></summary>

| Command | Purpose |
|---|---|
| `audiostrada [FILE...]` | Opens the main window with a project or audio files |
| `audiostrada diagnose` | Checks real-time priority, PipeWire buffers, CPU governor and kernel preemption, with fixes |
| `audiostrada devices` | Lists audio devices |
| `audiostrada tone` | Plays a 440 Hz test tone at -18 dBFS on every output |
| `audiostrada monitor` | Shows input levels |
| `audiostrada play FILE...` | Plays files together, one track each (`--loop` to loop) |
| `audiostrada render FILE... --output mix.wav` | Mixes files offline into a 32-bit float WAV |
| `audiostrada latency` | Measures the round-trip latency through a loopback (output 1 to input 1) |
| `audiostrada compare A B` | Compares two files sample by sample (null test) |
| `audiostrada plugins [--rescan]` | Lists the installed plugins, scanning new ones |
| `audiostrada mcp [--connect PORT]` | Serves the Model Context Protocol, headless or driving a window started with `--control PORT` |

`audiostrada help` lists every option. Log verbosity is set with `AUDIOSTRADA_LOG`, for example
`AUDIOSTRADA_LOG=debug,audiostrada::rt=trace`.

</details>

<details>
<summary><strong>Development</strong></summary>

AudioStrada is written in Rust.

| Crate | Role |
|---|---|
| `audiostrada-core` | Project model, undo and redo, versioned serialization |
| `audiostrada-engine` | Real-time audio graph, scheduler, transport |
| `audiostrada-io` | Audio backends |
| `audiostrada-plugins` | Plugin hosting |
| `audiostrada-dsp` | Built-in effects |
| `audiostrada-media` | Decoding, encoding, resampling, peak files |
| `audiostrada-mp3` | MP3 encoder, run as a separate process |
| `audiostrada-midi` | MIDI devices, clips and files |
| `audiostrada-ui` | User interface (egui and wgpu) |
| `audiostrada-license` | Licenses of the official builds |
| `audiostrada-rt` | Real-time safety tooling |
| `audiostrada-app` | Application binary |

Code running on the audio thread must not allocate, lock or make system calls:

- wrap audio callbacks in `audiostrada_rt::rt_section`; in debug builds any allocation inside is
  reported (`audiostrada_rt::alloc_violations`);
- talk to other threads through `audiostrada_rt::channel` only;
- log from the audio thread with `audiostrada_rt::RtLogger`, never with `tracing` directly.

</details>

## Contributing

Bug reports and ideas are welcome in [Issues](https://github.com/audiostrada/audiostrada/issues)
and [Discussions](https://github.com/audiostrada/audiostrada/discussions). Before sending code,
read [CONTRIBUTING.md](CONTRIBUTING.md). Security issues: see [SECURITY.md](SECURITY.md).

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). The AudioStrada name and logo are covered by
[TRADEMARKS.md](TRADEMARKS.md).

The families of third-party plugins use the data of
[PluginDB](https://github.com/blakebratcher/plugindb) (CC0 1.0).
