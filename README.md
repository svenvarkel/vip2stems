# vip2stems

Extract per-track WAV stems from **Samplitude `.VIP` projects** without Samplitude.

Samplitude (SEK'D / Magix) saves a project as a `.VIP` file that points to source WAVs and
describes the edit: which part of which file plays where, with fades, gain and mutes. Without
Samplitude, the raw WAVs are useless, because they are hour-long takes and cut-up pieces.
`vip2stems` reads the VIP and renders one WAV per track, as the edit actually plays. All stems
start at time 0. Drop them into Logic, Reaper, Ableton or any other DAW at bar 1 and everything
lines up.

## Install

```sh
cargo install --path .
brew install rubberband   # optional: needed only for objects with pitch shift
```

## Usage

```sh
vip2stems song.VIP                     # -> song_stems/ next to the VIP
vip2stems *.VIP -o ~/stems             # batch -> ~/stems/<project>/
vip2stems song.VIP --list              # show tracks and objects, render nothing
vip2stems song.VIP --search /Volumes/old_disk/audio   # extra place to look for source WAVs
```

Source files are found by file name (case-insensitive) under the VIP's folder and any
`--search` folders. When several files share a name, the one whose parent folders best match
the original Windows path wins. A tie is reported as ambiguous instead of guessed.

Output is 32-bit float WAV at the project sample rate, mono or stereo depending on the track's
sources. Files are named `NN_TrackName.wav`, where `NN` is the track index in the project.

## What is rendered

| Included | Not included |
|---|---|
| Source region and timeline position of every object | Plugins (VST/DirectX), track EQ/dynamics |
| Fades and crossfades (linear) | Faders, pan, aux sends, buses, FX returns |
| Object gain | Volume/pan automation |
| Muted objects removed | Time-stretch (reported) |
| Overlaps: the later object covers the earlier one | Resampling (a mismatch is reported) |
| Pitch shift (via `rubberband` CLI) | MIDI tracks (reported as "no audio file") |

The overlap rule and the mute flag were checked against an original Samplitude mixdown. The
render matched sample for sample a Python prototype that had been validated against that mix.

## Exit status and safety

- `0`: everything rendered.
- `1`: some project failed to parse, or some sources were missing, unreadable or too short. The
  other stems are still written, and the problems are listed at the end.
- Output goes to `<dir>.partial/` and is renamed when done. An existing output dir is never
  overwritten. A leftover `.partial` dir from an interrupted run is safe to delete.
- Source files and the VIP are only ever read.

## Compatibility

Tested on projects from roughly Samplitude 6 to 11 (object record sizes 368, 408, 416 and 456
bytes). 172 projects parse cleanly. Projects from both older layouts were rendered and checked.

## VIP format notes

A VIP is a RIFF file with form type `SEKD`. The parts used here (all integers little-endian):

```
RIFF 'SEKD'
├─ SVIP                 header; sample rate at +16
├─ LIST 'phys'          source files: 'file' chunks (520 B), full Windows path at +260 (cp1257)
├─ LIST 'trks'
│   └─ LIST 'trck'      one per track
│       ├─ trci         track info; name at +44
│       └─ LIST 'objs'  objects, each 'objc' followed by its own sub-chunks
│           ├─ objc     @0 file index (0xFFFFFFFF = MIDI/empty), @8/@12 source start/end,
│           │           @16/@24 timeline start/end (samples), @48 flags (0x80 = muted),
│           │           @72/@80 fade in/out length, @88 gain (65535 = 1.0), @204 name
│           └─ LIST 'AUFX'  object effects; AFXP records: name at +4, value (f32) at +36
│                           ("pitch factor" in semitones, "tempo factor")
├─ LIST 'crss'          markers
└─ LIST 'INFO'          title, artist, comment
```

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your
option.
