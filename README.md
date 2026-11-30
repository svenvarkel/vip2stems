# vip2stems

**Get your audio back out of old Samplitude projects, without Samplitude.**

`vip2stems` reads a Samplitude `.VIP` project and renders one WAV file per track, exactly as the
edit plays: the right part of the right take, in the right place, with fades and gain. Every
stem starts at time 0. Drop the stems into Logic Pro, Reaper, Ableton Live, Pro Tools or any
other DAW at bar 1 and the arrangement lines up.

```text
$ vip2stems song.VIP -o ~/stems
== song.VIP -> /Users/me/stems/song
   00_BD.wav (1 ch)
   01_SD.wav (1 ch)
   ...
   14_GL1.wav (2 ch)
   42_BV3.wav (1 ch)
   42 stems, 316.7s, 0 problem(s)
```

## Why

Samplitude (SEK'D, later Magix) saved a project as a `.VIP` file. The file holds no audio. It
points to source WAVs and describes the edit: which slice of which file plays where, with fades,
gain, mutes and crossfades. Without Samplitude the source folder is a heap of hour-long takes and
cut fragments such as `0235_32.WAV` and `02_song77_M32_T176.WAV`, and nobody can tell what
plays where. If you moved to another DAW or OS years ago, those sessions are locked away.

`vip2stems` reverse-engineers enough of the format to rebuild the edit, so the multitracks
become usable again for remixing, remastering or archiving.

## Features

- Renders every track that has audio: source region, timeline position, fades and crossfades,
  object gain, muted objects, overlapping objects, pitch-shifted objects.
- Batch mode: pass any number of projects, and a broken one does not stop the rest.
- Finds moved source files by name, under the project folder and any extra `--search` folders.
- `--list` shows the whole edit (tracks, objects, times, gain, flags) without rendering.
- Writes `project.txt` next to the stems: title, artist, tempo, time signature, markers and a
  track table.
- Writes an FCPXML timeline and a tempo/marker MIDI file for importing the stems into Logic Pro
  (or Final Cut Pro) as a ready project.
- Never modifies your projects or source audio. Output is written atomically and existing
  output is never overwritten.
- Clear report at the end: missing or unreadable sources, MIDI objects, and anything rendered
  approximately.

## Installation

You need a Rust toolchain ([rustup.rs](https://rustup.rs)), 1.88 or newer.

```sh
cargo install --git https://github.com/svenvarkel/vip2stems
```

or from a clone:

```sh
git clone https://github.com/svenvarkel/vip2stems
cd vip2stems
cargo install --path .
```

Optional: [Rubber Band](https://breakfastquay.com/rubberband/) is used for objects that
Samplitude pitch-shifted. Without it those objects are rendered unshifted and reported.

```sh
brew install rubberband        # macOS
sudo apt install rubberband-cli # Debian/Ubuntu
```

## Usage

```sh
vip2stems song.VIP                          # -> song_stems/ next to song.VIP
vip2stems song.VIP -o ~/stems               # -> ~/stems/song/
vip2stems */*.VIP -o ~/stems                # many projects -> ~/stems/<project>/
vip2stems song.VIP --list                   # inspect the edit, write nothing
vip2stems song.VIP --search /Volumes/Backup/audio --search ~/old_takes
```

| Option | Meaning |
|---|---|
| `-o, --out-dir DIR` | Write each project's stems to `DIR/<project>/` instead of `<project>_stems/` beside the VIP |
| `--list` | Print tracks and objects. Muted objects are marked `MUTED`, MIDI objects `no audio file` |
| `--search DIR` | Extra folder to search for source audio (repeatable). The VIP's own folder is always searched, recursively |
| `-h, --help` / `-V, --version` | Help / version |

> **Tip:** if your projects live on a read-only or synced volume (NAS, cloud drive), always use
> `-o` so that nothing is written next to the projects.

### Output

- One file per track: `NN_TrackName.wav`, where `NN` is the track's position in the project.
- 32-bit float WAV at the project's sample rate. There is no clipping, even where object gain
  pushed a take above 0 dBFS.
- Mono or stereo per track, depending on its sources. A track that mixes mono and stereo takes
  becomes stereo.
- All stems from one project have the same length and start at project time 0.
- A track whose sources are all missing produces no file rather than a silent one.
- `project.txt` holds the project metadata. Set the tempo in your DAW before importing, and use
  the marker times to rebuild the song structure:

```text
Samplitude project: song_mix.VIP
Title:              Napilt mööda
Artist:             Varkel
BWF origination:    2007-05-26 14:19:39

Sample rate:        44100 Hz
Tempo:              155.000 BPM
Time signature:     4/4
Stem length:        5:16.662 (13964812 samples)

Markers
    0:04.637      204476  Algus
    0:35.612     1570475  I salm
    1:35.972     4232358  I ref
    ...

Tracks
   0  00_BD.wav              BD           mono   1 object(s)
  18  18_GS1.wav             GS1          mono   4 object(s), 2 muted
  ...
```

  A tempo of exactly 120 BPM is marked as Samplitude's default, because in many sessions it
  was never set. Punch-in/out markers are left out.

- `<project>.fcpxml`: a timeline with every stem on its own lane at time 0, plus the project
  markers. In Logic Pro use **File > Import > Final Cut Pro XML**; each stem becomes a track.
  It uses the same structure Logic Pro 13 exports (FCPXML 1.8) and points to the stems by
  absolute path, so import it before moving the stems folder.
- `tempo.mid`: tempo, time signature and markers. FCPXML has no tempo, so drag this file to
  bar 1 of the imported project and let Logic import its tempo.

### Exit status

| Code | Meaning |
|---|---|
| `0` | Every project rendered completely |
| `1` | At least one project could not be parsed, or a source file was missing, unreadable, too short or ambiguous. The other stems are still written, and every problem is listed |

## What is rendered, and what is not

The goal is the raw edit: what you recorded and how you cut it, ready to be mixed again.

| Rendered | Not rendered |
|---|---|
| Object source region and timeline position | Plugins (VST/DirectX), track EQ and dynamics |
| Fades and crossfades (linear curve) | Track faders, pan, aux sends, buses, FX returns |
| Object gain | Volume and pan automation |
| Muted objects (left out) | Object pan |
| Overlaps (the later object covers the earlier one) | Time-stretched objects (rendered unstretched, reported) |
| Pitch shift (via Rubber Band) | MIDI objects (listed and reported) |
| | Sample-rate conversion (a mismatch is reported) |

The overlap and mute rules were checked against an original mixdown rendered by Samplitude.
Fades use a linear curve. Most fades in real projects are a few milliseconds long, so the curve
shape is inaudible there.

## Compatibility

Tested on 172 real projects from roughly Samplitude 6 to Samplitude 11, covering all four object
record layouts seen so far (368, 408, 416 and 456 bytes). All 172 parse, and projects from each
older layout were rendered and checked.

Source audio: WAV, 8–32-bit integer PCM or 32-bit float, mono or stereo, including
`WAVE_FORMAT_EXTENSIBLE`. Sources with more than two channels use the first two. Samplitude's
own non-WAV formats (`.HDP` peak files, `.SPC`/`.TMP` temporary files) are not audio sources.

Developed and tested on macOS. The code is plain Rust with no platform-specific parts, so Linux
and Windows should work too. Reports are welcome.

## Troubleshooting

| Message | What to do |
|---|---|
| `...: not found` | The source WAV is not under the project folder. Point to it with `--search DIR` |
| `...: ambiguous: N files named like this` | Several files share that name and the folder structure does not tell them apart. Narrow `--search` or remove the duplicates |
| `file has fewer` frames | The source file is shorter than the edit expects (truncated copy?). The missing part is silent |
| `pitch shift ... skipped` | Install Rubber Band |
| `... already exists` | Output is never overwritten. Delete the old stems or pick another `-o` |
| `... left over from an interrupted run` | A previous run was killed. The `.partial` folder is safe to delete |
| `not a Samplitude VIP` / `truncated or corrupt` | The file is not a VIP, or it is damaged. Try the project's `_BAK` copies |

## How it works

A `.VIP` file is a RIFF container with form type `SEKD`. The parts `vip2stems` uses (integers
are little-endian, strings are Windows-1257):

```text
RIFF 'SEKD'
├─ SVIP                 project header; sample rate at +16
├─ LIST 'phys'          source files: 'file' chunks (520 B), full Windows path at +260
├─ LIST 'trks'
│   └─ LIST 'trck'      one per track
│       ├─ trci         track info; name at +44
│       └─ LIST 'objs'  objects; each 'objc' is followed by its own sub-chunks
│           ├─ objc     @0  index into 'phys' (0xFFFFFFFF = MIDI/empty object)
│           │           @8  / @12  source start / end      (sample frames)
│           │           @16 / @24  timeline start / end    (sample frames)
│           │           @48 flags (0x80 = muted)
│           │           @72 / @80  fade-in / fade-out length
│           │           @88 gain (65535 = unity)
│           │           @204 object name
│           └─ LIST 'AUFX'  object effects, nested AFXE/AFXD lists of AFXP records:
│                           u32 id, name[20] at +4, f32 value at +36
│                           ("pitch factor" = semitones, "tempo factor" = stretch)
├─ PROI                project info: +24/+28 time signature, +32 tempo (f32 BPM)
├─ LIST 'crss'          markers: 'crsr' (232 B), @0 position, @8 flags
│                       (0x2000/0x4000 = punch in/out), name at +12
├─ broa                 BWF 'bext' layout; origination date/time at +320/+330
└─ LIST 'INFO'          title, artist, engineer, comment, copyright
```

Rendering rules:

1. Drop muted objects.
2. Sort objects on a track by start time. When an object starts inside the previous one (beyond
   that one's fade-out), it cuts the previous one off, keeping only a crossfade as long as its
   own fade-in.
3. For each object, read `end - start` frames from the source at the source offset, apply
   pitch shift, linear fades and gain, and add the result to the track at its timeline position.

No documentation for the format exists. Everything above was worked out from real projects
and checked against Samplitude's own mixdowns. Corrections and samples from other Samplitude
versions are welcome.

## Development

```sh
cargo test                 # unit tests + end-to-end tests on synthetic VIP files
cargo clippy --all-targets
cargo fmt
```

`reference/vip2stems.py` is the Python prototype the format was worked out with. The Rust
output was checked against it sample for sample on a real 79-track project (maximum difference
0). `docs/` holds the design notes.

## Roadmap

- Export MIDI objects as `.mid` files per track.
- Export the edit as an FCPXML timeline (importable into Logic Pro and Final Cut Pro) that
  references the original WAVs, as an alternative to rendered stems.
- RF64 output for stems longer than the 4 GiB WAV limit (about 3.4 hours of stereo float at 44.1 kHz).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE](LICENSE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.

---

*Samplitude is a trademark of its respective owner. This project is not affiliated with or
endorsed by Magix or SEK'D.*
