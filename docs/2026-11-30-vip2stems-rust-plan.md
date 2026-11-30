# vip2stems (Rust): extract per-track WAV stems from Samplitude VIP projects

## Intent

> "kas sa saaksid ehitada Rustis "Extract WAV-s from Samplitude VIP" konverteri, mida ma saaks
> käsurealt kasutada? Mul on palju neid vanu Samplitude projekte, kust on vaja WAV-id kätte saada."

Context: a Python prototype (`reference/vip2stems.py`) already renders `02_napilt_m88da_mix.VIP`
correctly. It was validated against the original 2007 unmastered mixdown: cross-correlation,
the overlap rule and the mute flag were all decided empirically.

## Acceptance criteria

1. `vip2stems PROJECT.VIP [...more.VIP]` writes one WAV per track that has playable objects,
   into `<vip-stem>_stems/` next to each VIP, or into `-o DIR/<vip-stem>/`. Each stem starts at
   project time 0, and all stems from one VIP have the same length.
2. Each stem contains the edit as Samplitude plays it: the correct source region, timeline
   position, fades/crossfades, object gain, muted objects removed, the later object covering an
   earlier one on overlap, and pitch shift when `rubberband` is on PATH. Plugins, faders, pan,
   buses and automation are left out.
3. `--list` prints tracks and objects (time, source, gain, flags, MUTED) without rendering.
4. Works on all four observed objc variants (368/408/416/456 B, Samplitude ~6–11).
5. Sources are resolved by basename (case-insensitive) under the VIP's directory tree plus any
   `--search DIR`. A missing or unreadable source is a warning: that object renders as silence,
   the summary lists it, and the exit code is non-zero, but the other stems are still written.
6. Reads WAV PCM 16/24/32-bit int and 32-bit float, mono or stereo (WAVE_FORMAT_EXTENSIBLE too).
   A stem's channel count is the maximum over its sources; mono sources go to both channels of a
   stereo stem. Output is 32-bit float at the project sample rate.
7. Warns about what it cannot do: tempo factor ≠ 1, source sample rate ≠ project rate,
   >2 channels, pitch requested but no `rubberband`, non-WAV source.

## Verification

| # | Tier |
|---|------|
| 1, 2 | **Parity vs real data**: render `02_napilt_m88da_mix.VIP` with both Rust and the Python reference. Every non-pitched stem must match within 1e-6 (max abs diff). The two pitch-shifted stems (BV3/BV4) must match within rubberband nondeterminism (outside the pitched objects ≤1e-6). |
| 2 | Unit: overlap resolution, mute, fades (ported from the Python `_selftest`) |
| 3 | Integration: `--list` output on the same VIP, object count = 178 |
| 4 | Integration: `--list` + render on one VIP per variant from Synology (unelaul_BAK0 368, spring 408, napilt 416, Gaia/Amanita 456). Check: no panics, the srclen==tllen invariant holds, and stems are non-silent. |
| 5 | Unit (resolver) + integration: VIP with one source renamed away → warning, silence, exit≠0, other stems present |
| 6 | Unit: hound round-trip of generated 16/24/float, mono/stereo fixtures |
| 7 | Unit on parsed fixtures where feasible; otherwise manual check of the output line |

## Approach

New repo `~/dev/vip2stems` (git, main). Single binary crate, edition 2024.

Dependencies: `clap` (derive), `hound` (WAV read/write, seek), `anyhow`, `encoding_rs`
(cp1257 strings). Pitch shift shells out to the `rubberband` CLI through temp files. No crate
binding; it is optional at runtime.

Modules:
- `src/vip.rs`: RIFF walker plus the model. `Project { sample_rate, tracks: Vec<Track> }`,
  `Track { idx, name, objects }`, `Object { file, src0, tl0, tl1, fade_in, fade_out, gain,
  flags, pitch, tempo }`. Layout (all variants):
  - SVIP+16: sample rate. `LIST phys` → `file` (520 B): full path at +260 (cp1257, C string).
  - `LIST trks/LIST trck/trci`: name at +44.
  - `objc`: @0 phys index, @8/@12 source start/end, @16/@24 timeline start/end, @48 flags
    (bit 0x80 = muted), @72/@80 fade in/out, @88 gain (65535 = 1.0).
  - Object sub-chunks after `objc` up to the next `objc`: an `AFXP` (44 B) has u32 id,
    name[20] at +4, and value f32 at +36. Use `pitch factor` (semitones) and `tempo factor`.
  - Bounds-checked everywhere. On malformed chunks, stop walking that list and warn; never panic.
- `src/resolve.rs`: index basename→path once per VIP (walk VIP dir and `--search` dirs).
  Fallback match for Synology-mangled names: compare ASCII-only skeletons (drop non-ASCII and
  `%XX`) and accept only a unique hit.
- `src/render.rs`: `resolve_overlaps`, mute filter, per-object read (hound seek + read n frames,
  int→float normalisation), linear fades, gain, optional rubberband, mix into the track buffer.
  One track in memory at a time.
- `src/main.rs`: CLI, batch loop, summary, exit code.
- `tests/`: unit tests in modules. A parity test against real data runs only when the env var
  `VIP2STEMS_PARITY_DIR` is set, because 2 GB of audio does not go into the repo.

Order: vip parser + `--list` → render without pitch → parity vs Python → pitch → variants check.
Rollback: standalone tool. It writes only into new `*_stems` dirs and refuses to overwrite an
existing non-empty output dir unless `--force` is given. It never modifies sources.

Out of scope: plugin/fader/pan rendering, AAF/RPP export, time-stretch, resampling,
HDP/proprietary source formats, FreezeData specifics.

## Plan review (Codex, 2026-11-30)

Verified each finding. Decisions:

1. **Real, partly addressable.** No Samplitude is available, so isolated exports are impossible.
   AC2 is understood as: matches the prototype's rules, which were validated against the original
   2007 mixdown (overlap rule, mute flag 0x80). Fade curve stays linear (documented approximation).
2. **Real.** Keep `src1` in the model, check `src1-src0 == tl1-tl0`, and warn per object.
   Move the variant check to right after the parser (step 2, not last). Extra check per variant:
   `src1 <= source frame count` for every resolved object (catches wrong offsets/units).
3. **Real.** Several files with the same basename: prefer the candidate whose trailing path
   components match the original Windows path best. A tie means unresolved, with a warning.
4. **Real.** Parity compares Rust channel c against Python channel `min(c, 1)` (mono stem vs
   Python's duplicated stereo). Output header (channels, rate) is tested separately with a
   synthetic 48 kHz fixture.
5. **Real.** Rubberband is deterministic for the same version and args. Rust uses the exact
   prototype invocation (`rubberband -q -p <semis>`) and expects ≤1e-6, same frame and channel
   count. The rubberband version is recorded in the test output.
6. **Real.** Hand-built WAV fixtures (raw header bytes) for int32 PCM and WAVE_FORMAT_EXTENSIBLE,
   with known sample values.
7. **Real.** Add a synthetic VIP builder in tests (RIFF SEKD + phys + trks/objc + AFXP). It
   drives integration tests for multi-input, `-o`, the `--list` fields, a missing source, an
   unreadable (truncated) source and a truncated VIP. The real-data parity run is a release
   prerequisite (run manually, result noted in the commit message).
8. **Real.** A structural parse error fails that project: no stems, error in the summary,
   non-zero exit. The batch continues with the next VIP.
9. **Accepted, `--force` cut.** Output is written to `<dir>.partial/` and renamed to `<dir>`
   on success. If the target exists, refuse and skip that VIP. A crash leaves only a
   `.partial` dir, which is safe to delete.
10. **Accepted, cut.** No Synology-mangled-name heuristic in v1. Unresolved files are listed,
    and `--search` covers moved folders.
