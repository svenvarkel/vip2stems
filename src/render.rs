//! Turn a track's objects into one stem buffer: edits, fades, gain, mute, overlap, pitch.

use crate::resolve::Resolver;
use crate::vip::{Object, Track};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Default)]
pub struct Report {
    /// Missing/unreadable/truncated sources: the stems are incomplete, exit code is non-zero.
    pub problems: BTreeSet<String>,
    /// Things we rendered approximately or skipped (tempo, sample-rate mismatch, no rubberband).
    pub notes: BTreeSet<String>,
}

pub struct Stem {
    pub channels: u16,
    /// Objects actually mixed in (source found and readable).
    pub objects: usize,
    /// Interleaved samples, `length * channels`.
    pub data: Vec<f32>,
}

/// Drop muted objects; a later object covers an earlier one on the same track and only its
/// fade-in length crossfades. Checked against the original mixdown: summing both or cutting the
/// head of the later object matched worse.
pub fn resolve_overlaps(objs: &[Object]) -> Vec<Object> {
    let mut v: Vec<Object> = objs.iter().filter(|o| !o.muted()).cloned().collect();
    v.sort_by_key(|o| o.tl0);
    for i in 1..v.len() {
        let (b_tl0, b_fin) = (v[i].tl0, v[i].fade_in);
        let a = &mut v[i - 1];
        let cut = b_tl0 + b_fin.max(1);
        if a.tl1 > cut && a.tl1 - b_tl0 > a.fade_out + 8 {
            a.src1 -= a.tl1 - cut;
            a.tl1 = cut;
            a.fade_out = cut - b_tl0;
        }
    }
    v
}

/// Timeline end of everything that will actually be heard.
pub fn playable_end(tracks: &[Track]) -> i64 {
    tracks
        .iter()
        .flat_map(|t| resolve_overlaps(&t.objects))
        .map(|o| o.tl1)
        .max()
        .unwrap_or(0)
}

pub struct Audio {
    pub channels: usize,
    pub sample_rate: u32,
    /// Interleaved, zero-padded to the requested frame count.
    pub data: Vec<f32>,
    /// Frames actually present in the file.
    pub frames_read: usize,
}

/// Read `frames` frames starting at frame `start`, as float in [-1, 1).
pub fn read_region(path: &Path, start: u64, frames: usize) -> Result<Audio> {
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 1..=32) | (hound::SampleFormat::Float, 32) => {}
        (f, b) => anyhow::bail!("unsupported sample format {f:?} {b}-bit"),
    }
    let mut data = vec![0f32; frames * ch];
    let total = r.duration() as u64;
    let mut got = 0usize;
    if start < total {
        r.seek(start as u32)?;
        let want = (total - start).min(frames as u64) as usize * ch;
        match spec.sample_format {
            hound::SampleFormat::Float => {
                for (slot, s) in data.iter_mut().zip(r.samples::<f32>().take(want)) {
                    let Ok(s) = s else { break }; // truncated file: keep what we have
                    *slot = s;
                    got += 1;
                }
            }
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
                for (slot, s) in data.iter_mut().zip(r.samples::<i32>().take(want)) {
                    let Ok(s) = s else { break };
                    *slot = s as f32 * scale;
                    got += 1;
                }
            }
        }
    }
    Ok(Audio {
        channels: ch,
        sample_rate: spec.sample_rate,
        data,
        frames_read: got / ch,
    })
}

fn linspace(i: usize, k: usize, from: f64, to: f64) -> f32 {
    // numpy.linspace semantics, so stems match the Python reference sample for sample
    if k == 1 || i + 1 == k {
        return if k == 1 { from as f32 } else { to as f32 };
    }
    (i as f64 * ((to - from) / (k - 1) as f64) + from) as f32
}

/// Linear fades; Samplitude's own curve is unverified (fades are mostly ~4 ms).
fn envelope(n: usize, fin: i64, fout: i64) -> Vec<f32> {
    let mut env = vec![1f32; n];
    if fin > 0 {
        let k = (fin as usize).min(n);
        (0..k).for_each(|i| env[i] = linspace(i, k, 0.0, 1.0));
    }
    if fout > 0 {
        let k = (fout as usize).min(n);
        (0..k).for_each(|i| env[n - k + i] *= linspace(i, k, 1.0, 0.0));
    }
    env
}

fn pitch_shift(rubberband: &Path, x: &[f32], ch: u16, sr: u32, semis: f32) -> Result<Vec<f32>> {
    let t = tempfile::tempdir()?;
    let (a, b) = (t.path().join("a.wav"), t.path().join("b.wav"));
    write_wav(&a, ch, sr, x)?;
    let out = Command::new(rubberband)
        .arg("-q")
        .arg("-p")
        .arg(semis.to_string())
        .arg(&a)
        .arg(&b)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "rubberband: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let n = x.len() / ch as usize;
    let y = read_region(&b, 0, n)?;
    anyhow::ensure!(
        y.frames_read >= n,
        "rubberband returned {} of {n} frames",
        y.frames_read
    );
    anyhow::ensure!(
        y.channels == ch as usize,
        "rubberband changed channel count"
    );
    Ok(y.data) // read_region trims/pads to the requested length
}

/// Plain RIFF WAV caps at 4 GiB (~3.4 h stereo float @ 44.1k).
pub fn fits_wav(samples: usize) -> bool {
    samples as u64 * 4 + 64 <= u32::MAX as u64
}

pub fn write_wav(path: &Path, channels: u16, sample_rate: u32, data: &[f32]) -> Result<()> {
    anyhow::ensure!(
        fits_wav(data.len()),
        "{}: over the 4 GiB WAV limit",
        path.display()
    );
    let spec = hound::WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)
        .with_context(|| format!("create {}", path.display()))?;
    for &s in data {
        w.write_sample(s)?;
    }
    w.finalize()?;
    Ok(())
}

pub struct Ctx<'a> {
    pub resolver: &'a Resolver,
    pub sample_rate: u32,
    pub length: usize,
    pub rubberband: Option<&'a Path>,
}

/// Render one track. `None` when nothing on it is audible.
pub fn render_track(t: &Track, ctx: &Ctx, rep: &mut Report) -> Result<Option<Stem>> {
    let objs = resolve_overlaps(&t.objects);
    if objs.is_empty() {
        return Ok(None);
    }
    let label = format!("track {} '{}'", t.idx, t.name);

    // Resolve sources first: the stem's channel count is the widest source (capped at stereo).
    let mut srcs: Vec<Option<(PathBuf, usize)>> = Vec::new();
    for o in &objs {
        let src = match ctx.resolver.resolve(&o.file) {
            Ok(p) => match hound::WavReader::open(&p) {
                Ok(r) => Some((p, r.spec().channels.max(1) as usize)),
                Err(e) => {
                    rep.problems
                        .insert(format!("{}: unreadable ({e})", p.display()));
                    None
                }
            },
            Err(e) => {
                rep.problems.insert(format!("{}: {e}", o.file));
                None
            }
        };
        srcs.push(src);
    }
    let ch = srcs.iter().flatten().map(|s| s.1).max().unwrap_or(1).min(2);
    let mut out = vec![0f32; ctx.length * ch];
    let mut mixed = 0;

    for (o, src) in objs.iter().zip(&srcs) {
        if o.tl1 < o.tl0 || o.src1 < o.src0 {
            rep.problems.insert(format!(
                "{label}: object '{}' has reversed bounds, skipped",
                o.name
            ));
            continue;
        }
        let n = (o.tl1 - o.tl0) as usize;
        if o.src1 - o.src0 != o.tl1 - o.tl0 {
            rep.notes.insert(format!(
                "{label}: object '{}' source/timeline length differ",
                o.name
            ));
        }
        if (o.tempo - 1.0).abs() > 1e-4 {
            rep.notes.insert(format!(
                "{label}: object '{}' time-stretch {} ignored",
                o.name, o.tempo
            ));
        }
        let Some((path, _)) = src else { continue };
        let a = match read_region(path, o.src0.max(0) as u64, n) {
            Ok(a) => a,
            Err(e) => {
                rep.problems
                    .insert(format!("{}: unreadable ({e})", path.display()));
                continue;
            }
        };
        if a.frames_read < n {
            rep.problems.insert(format!(
                "{}: needs frames {}..{}, file has fewer (object '{}' partly silent)",
                path.display(),
                o.src0,
                o.src0 + n as i64,
                o.name
            ));
        }
        if a.sample_rate != ctx.sample_rate {
            rep.notes.insert(format!(
                "{}: {} Hz in a {} Hz project, not resampled",
                path.display(),
                a.sample_rate,
                ctx.sample_rate
            ));
        }
        if a.channels > 2 {
            rep.notes.insert(format!(
                "{}: {} channels, using the first two",
                path.display(),
                a.channels
            ));
        }
        let mut x = vec![0f32; n * ch];
        for i in 0..n {
            for c in 0..ch {
                x[i * ch + c] = a.data[i * a.channels + c.min(a.channels - 1)];
            }
        }
        if o.pitch != 0.0 {
            match ctx.rubberband {
                Some(rb) => match pitch_shift(rb, &x, ch as u16, ctx.sample_rate, o.pitch) {
                    Ok(y) => x = y,
                    Err(e) => {
                        rep.notes.insert(format!(
                            "{label}: pitch shift failed ({e:#}), left unshifted"
                        ));
                    }
                },
                None => {
                    rep.notes.insert(format!(
                        "{label}: pitch shift {:+} st skipped (install rubberband)",
                        o.pitch
                    ));
                }
            }
        }
        mixed += 1;
        let gain = o.gain();
        let env = envelope(n, o.fade_in, o.fade_out);
        for i in 0..n {
            let pos = o.tl0 + i as i64;
            if pos < 0 || pos as usize >= ctx.length {
                continue;
            }
            let e = env[i] * gain;
            for c in 0..ch {
                out[pos as usize * ch + c] += x[i * ch + c] * e;
            }
        }
    }
    Ok(Some(Stem {
        channels: ch as u16,
        objects: mixed,
        data: out,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(tl0: i64, tl1: i64, fin: i64, fout: i64, flags: u32) -> Object {
        Object {
            file: String::new(),
            name: String::new(),
            src0: 0,
            src1: tl1 - tl0,
            tl0,
            tl1,
            fade_in: fin,
            fade_out: fout,
            gain_raw: 65535,
            flags,
            pitch: 0.0,
            tempo: 1.0,
        }
    }

    #[test]
    fn overlap_mute_crossfade() {
        let v = resolve_overlaps(&[
            obj(4000, 9000, 176, 176, 0x100),
            obj(1000, 5000, 176, 176, 0x100),
        ]);
        assert_eq!(
            (v[0].tl1, v[0].fade_out, v[0].src1, v[1].tl0),
            (4176, 176, 3176, 4000)
        );
        let v = resolve_overlaps(&[
            obj(0, 1176, 176, 176, 0x100),
            obj(1000, 2000, 176, 176, 0x100),
        ]);
        assert_eq!(v[0].tl1, 1176, "plain crossfade stays untouched");
        assert_eq!(
            resolve_overlaps(&[obj(0, 10, 0, 0, 0x200180), obj(0, 10, 0, 0, 0x100)]).len(),
            1
        );
    }

    #[test]
    fn fades_are_linear_and_hit_endpoints() {
        let e = envelope(10, 5, 3);
        assert_eq!(e[0], 0.0);
        assert_eq!(e[4], 1.0);
        assert_eq!(e[2], 0.5);
        assert_eq!(e[9], 0.0);
        assert_eq!(e[8], 0.5);
    }

    /// Hand-built headers, independent of hound's writer.
    fn wav_bytes(fmt: &[u8], data: &[u8]) -> Vec<u8> {
        let mut v = b"RIFF".to_vec();
        v.extend(((4 + 8 + fmt.len() + 8 + data.len()) as u32).to_le_bytes());
        v.extend(b"WAVEfmt ");
        v.extend((fmt.len() as u32).to_le_bytes());
        v.extend(fmt);
        v.extend(b"data");
        v.extend((data.len() as u32).to_le_bytes());
        v.extend(data);
        v
    }

    fn fmt_basic(tag: u16, ch: u16, bits: u16) -> Vec<u8> {
        let ba = ch * bits / 8;
        let mut f = Vec::new();
        f.extend(tag.to_le_bytes());
        f.extend(ch.to_le_bytes());
        f.extend(44100u32.to_le_bytes());
        f.extend((44100 * ba as u32).to_le_bytes());
        f.extend(ba.to_le_bytes());
        f.extend(bits.to_le_bytes());
        f
    }

    #[test]
    fn reads_int32_pcm() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("i32.wav");
        let data: Vec<u8> = [i32::MIN, 0, 1 << 30]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        std::fs::write(&p, wav_bytes(&fmt_basic(1, 1, 32), &data)).unwrap();
        let a = read_region(&p, 0, 4).unwrap();
        assert_eq!(a.data, vec![-1.0, 0.0, 0.5, 0.0]);
        assert_eq!(a.frames_read, 3);
        assert_eq!(read_region(&p, 2, 1).unwrap().data, vec![0.5]);
    }

    #[test]
    fn reads_extensible_24bit_stereo() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("ext.wav");
        let mut f = fmt_basic(0xFFFE, 2, 24);
        f.extend(22u16.to_le_bytes()); // cbSize
        f.extend(24u16.to_le_bytes()); // valid bits
        f.extend(3u32.to_le_bytes()); // channel mask FL|FR
        f.extend([
            1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71,
        ]); // KSDATAFORMAT_SUBTYPE_PCM
        let s24 = |v: i32| v.to_le_bytes()[..3].to_vec();
        let data: Vec<u8> = [1 << 22, -(1 << 23), -(1 << 22), 0]
            .iter()
            .flat_map(|&v| s24(v))
            .collect();
        std::fs::write(&p, wav_bytes(&f, &data)).unwrap();
        let a = read_region(&p, 0, 2).unwrap();
        assert_eq!((a.channels, a.data), (2, vec![0.5, -1.0, -0.5, 0.0]));
    }
}
