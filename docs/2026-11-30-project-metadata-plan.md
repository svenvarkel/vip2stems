# Project metadata file in the stems folder

## Intent

> "Kas saad nii teha, et kirjutad stem-ide folderisse ka tekstifaili kogu projekti metainfoga,
> sh tempoga? St et muuda seda Rust programmi vastavalt."
> (Context: the user currently cares about the "Ära valeta" album projects, 61 VIPs.)

## Acceptance criteria

1. Every render writes `project.txt` (UTF-8) into the stems folder, next to the WAVs. It is
   written inside `.partial/`, so it appears atomically with the stems.
2. The file contains, when present in the VIP:
   - source VIP file name and absolute path, vip2stems version;
   - RIFF INFO tags with readable labels (INAM Title, IART Artist, IENG Engineer,
     ICMT Comment, ICOP Copyright, ITCH Technician; unknown tags are printed raw);
   - save date and time from `broa` (BWF bext layout: date at +320, time at +330);
   - sample rate, **tempo (BPM)**, time signature, project length (m:ss.mmm and samples).
     A tempo of exactly 120 is flagged as "Samplitude default, may never have been set";
   - markers: time (m:ss.mmm), sample position and name, sorted by time. Punch in/out markers
     (flags 0x2000 / 0x4000) are left out. Other nonzero flags are shown in hex;
   - tracks: stem file name, track name, channels, number of objects rendered, number of muted
     objects and MIDI/no-audio objects. Tracks that produce no stem are listed if they have any
     objects;
   - the notes and problems from the render report.
3. `--list` prints the same project header (everything except the per-stem track table and the
   report) before the object listing.
4. Missing chunks (no PROI, INFO, crss or broa) leave their lines out, with no error. A
   malformed PROI or crsr (too short) is a structural parse error, like other chunks.
5. Existing behaviour and stems are unchanged (parity stays bit-exact).

## Verification

| # | Tier |
|---|------|
| 1, 2 | Integration: synthetic VIP with PROI, INFO, broa and crss (named, punch and flagged markers) → assert `project.txt` lines |
| 2 | Real data: render 02_napilt_m88da_mix.VIP and compare with known values: 155 BPM, 4/4, title "Napilt mööda", 2007-05-26 14:19:39, 12 named markers starting with "Algus" at 0:04.637, no PI/PO |
| 3 | Integration: `--list` output contains the tempo line |
| 4 | Integration: the existing minimal synthetic VIPs (no PROI etc.) still render; `project.txt` has no tempo line |
| 5 | Re-run the parity check vs the Python stems (max diff 0) |
| all | Render all 61 Ära valeta VIPs with `--list` (read only), with no failures |

## Approach

- `vip.rs`: `Project` gains `info: Vec<(String, String)>`, `tempo: Option<f32>`,
  `time_sig: Option<(i32, i32)>`, `saved: Option<String>`, `markers: Vec<Marker { pos, name,
  flags }>`. PROI layout: +20 sample rate, +24/+28 time signature, +32 f32 BPM. This was
  verified on 172 corpus VIPs and against MIDI tempos in 13 projects (10 exact, 3 explained).
  crsr layout: @0 i32 position, @8 u32 flags, name at 12..76 (cp1257).
- `src/meta.rs` (new): pure functions that format the header and the full `project.txt` from
  `Project` + rendered-track summaries + `Report`. Unit-testable without IO.
- `main.rs`: collect per-track summaries during the render loop, write `project.txt` before the
  rename, and print the header in `--list`.
- Rollback: additive. Revert the commit and nothing else changes; stems are untouched.

Out of scope: bar/beat positions (the grid origin is unverified: the first downbeat in the
napilt project is not at sample 0), tempo maps, `ccdt` CD data, machine-readable formats
(JSON).

## Plan review (Codex, 2026-11-30)

1. **Real.** "Project length" means the stem duration (`render::playable_end`). "Objects
   rendered" is counted inside `render_track` (objects actually mixed in) and returned in
   `Stem`, so main.rs does not repeat rendering decisions. Muted and no-audio counts come from
   the parsed track.
2. **Real.** The `broa` field is the BWF bext OriginationDate/Time. Without Samplitude we cannot
   prove it tracks saves, so it is labelled neutrally: "BWF origination (broa)".
3. **Real; AC4 changed.** Metadata parsing is lenient: a short or implausible PROI/crsr/broa
   field is skipped and never fails a project that rendered before. RIFF structure errors stay
   fatal, as now. Test: a synthetic VIP with a 10-byte PROI still renders.
4. **Partly.** A failure writing `project.txt` behaves exactly like a WAV write failure today:
   the error is reported, `.partial` stays and is documented as safe to delete. No new state.
   Rollback = revert; already generated `project.txt` files are harmless extra files.
5. **Accepted, AC3 cut.** `--list` stays unchanged.
