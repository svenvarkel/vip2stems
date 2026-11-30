//! End-to-end tests against synthetic VIP files built byte by byte.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = id.to_vec();
    v.extend((body.len() as u32).to_le_bytes());
    v.extend(body);
    if body.len() % 2 == 1 {
        v.push(0);
    }
    v
}

fn list(kind: &[u8; 4], kids: &[Vec<u8>]) -> Vec<u8> {
    let mut b = kind.to_vec();
    kids.iter().for_each(|k| b.extend(k));
    chunk(b"LIST", &b)
}

fn put(b: &mut [u8], at: usize, v: i32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

#[derive(Clone)]
struct Obj {
    file: i32,
    src0: i32,
    tl0: i32,
    len: i32,
    fin: i32,
    fout: i32,
    gain: i32,
    flags: i32,
    pitch: Option<f32>,
    name: &'static str,
}

fn obj(file: i32, src0: i32, tl0: i32, len: i32) -> Obj {
    Obj {
        file,
        src0,
        tl0,
        len,
        fin: 0,
        fout: 0,
        gain: 65535,
        flags: 0x100,
        pitch: None,
        name: "obj",
    }
}

fn objc(o: &Obj) -> Vec<Vec<u8>> {
    let mut b = vec![0u8; 416];
    for (at, v) in [
        (0, o.file),
        (8, o.src0),
        (12, o.src0 + o.len),
        (16, o.tl0),
        (24, o.tl0 + o.len),
        (48, o.flags),
        (72, o.fin),
        (80, o.fout),
        (88, o.gain),
    ] {
        put(&mut b, at, v);
    }
    b[120..120 + o.name.len()].copy_from_slice(o.name.as_bytes());
    b[204..204 + o.name.len()].copy_from_slice(o.name.as_bytes());
    let mut out = vec![chunk(b"objc", &b)];
    if let Some(p) = o.pitch {
        let mut a = vec![0u8; 44];
        a[0] = 1;
        a[4..16].copy_from_slice(b"pitch factor");
        a[36..40].copy_from_slice(&p.to_le_bytes());
        out.push(list(
            b"AUFX",
            &[list(b"AFXE", &[list(b"AFXD", &[chunk(b"AFXP", &a)])])],
        ));
    }
    out
}

fn vip(sr: u32, files: &[&str], tracks: &[(&str, Vec<Obj>)]) -> Vec<u8> {
    let mut svip = vec![0u8; 336];
    put(&mut svip, 16, sr as i32);
    let phys: Vec<Vec<u8>> = files
        .iter()
        .map(|f| {
            let mut b = vec![0u8; 520];
            let p = format!("H:\\old\\proj\\{f}");
            b[260..260 + p.len()].copy_from_slice(p.as_bytes());
            chunk(b"file", &b)
        })
        .collect();
    let trks: Vec<Vec<u8>> = tracks
        .iter()
        .map(|(name, objs)| {
            let mut trci = vec![0u8; 688];
            trci[44..44 + name.len()].copy_from_slice(name.as_bytes());
            let objs: Vec<Vec<u8>> = objs.iter().flat_map(objc).collect();
            list(b"trck", &[chunk(b"trci", &trci), list(b"objs", &objs)])
        })
        .collect();
    let mut body = b"SEKD".to_vec();
    body.extend(chunk(b"SVIP", &svip));
    body.extend(list(b"phys", &phys));
    body.extend(list(b"trks", &trks));
    chunk(b"RIFF", &body)
}

fn write_wav(path: &Path, sr: u32, ch: u16, data: &[f32]) {
    let spec = hound::WavSpec {
        channels: ch,
        sample_rate: sr,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    data.iter().for_each(|&s| w.write_sample(s).unwrap());
    w.finalize().unwrap();
}

fn read_wav(path: &Path) -> (hound::WavSpec, Vec<f32>) {
    let mut r = hound::WavReader::open(path).unwrap();
    (r.spec(), r.samples::<f32>().map(Result::unwrap).collect())
}

fn run(args: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vip2stems"))
        .args(args)
        .output()
        .unwrap()
}

fn ramp(n: usize) -> Vec<f32> {
    (0..n).map(|i| i as f32 / 1000.0).collect()
}

/// A project dir with mono `a.wav` (ramp), stereo `b.wav` (L=0.5, R=-0.5) at `sr`.
fn project(sr: u32, tracks: &[(&str, Vec<Obj>)]) -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    write_wav(&t.path().join("a.wav"), sr, 1, &ramp(1000));
    write_wav(&t.path().join("b.wav"), sr, 2, &[0.5, -0.5].repeat(1000));
    let v = t.path().join("song.VIP");
    fs::write(&v, vip(sr, &["a.wav", "b.wav", "gone.wav"], tracks)).unwrap();
    (t, v)
}

#[test]
fn renders_offsets_gain_fades_and_channels() {
    let mut a = obj(0, 100, 10, 20);
    a.gain = 32768; // ~0.5
    a.fin = 3;
    let (t, v) = project(
        48000,
        &[("Mono", vec![a]), ("Stereo", vec![obj(1, 0, 0, 5)])],
    );
    let out = run(&[&v]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dir = t.path().join("song_stems");

    let (spec, m) = read_wav(&dir.join("00_Mono.wav"));
    assert_eq!((spec.channels, spec.sample_rate), (1, 48000));
    assert_eq!(m.len(), 30, "every stem runs to the project end");
    assert!(m[..10].iter().all(|&s| s == 0.0));
    let g = (32768f64 / 65535.0) as f32;
    assert_eq!(m[10], 0.0, "fade-in starts at 0");
    assert_eq!(m[11], 0.101 * 0.5 * g);
    assert_eq!(m[15], 0.105 * g);

    let (spec, s) = read_wav(&dir.join("01_Stereo.wav"));
    assert_eq!(spec.channels, 2);
    assert_eq!(&s[..4], &[0.5, -0.5, 0.5, -0.5]);
    assert_eq!(s.len(), 60);
}

#[test]
fn mute_overlap_and_mixed_channel_track() {
    let mut muted = obj(0, 0, 0, 10);
    muted.flags = 0x200180;
    let first = obj(0, 0, 0, 100);
    let later = obj(1, 0, 50, 10); // covers `first` from 50 on, crossfade length max(fin,1) = 1
    let (t, v) = project(44100, &[("T", vec![first, later, muted])]);
    assert!(run(&[&v]).status.success());
    let (spec, s) = read_wav(&t.path().join("song_stems/00_T.wav"));
    assert_eq!(spec.channels, 2, "a mono + stereo track becomes stereo");
    assert_eq!(
        &s[2 * 5..2 * 5 + 2],
        &[0.005, 0.005],
        "mono duplicated to both sides"
    );
    assert_eq!(
        &s[2 * 55..2 * 55 + 2],
        &[0.5, -0.5],
        "later object wins, first is cut"
    );
    assert!(
        s[2 * 60..].iter().all(|&x| x == 0.0),
        "nothing of `first` after the cut"
    );
}

#[test]
fn missing_and_truncated_sources_fail_but_other_stems_are_written() {
    let (t, v) = project(
        44100,
        &[
            ("Ok", vec![obj(0, 0, 0, 10)]),
            ("Gone", vec![obj(2, 0, 0, 10)]),
            ("Short", vec![obj(0, 990, 0, 50)]),
        ],
    );
    let out = run(&[&v]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("gone.wav: not found"), "{err}");
    assert!(err.contains("file has fewer"), "{err}");
    let dir = t.path().join("song_stems");
    assert!(dir.join("00_Ok.wav").exists());
    let (_, short) = read_wav(&dir.join("02_Short.wav"));
    assert_eq!(short[9], 0.999);
    assert!(short[10..].iter().all(|&x| x == 0.0));
}

#[test]
fn broken_vip_fails_alone_in_a_batch_with_out_dir() {
    let (t, good) = project(44100, &[("T", vec![obj(0, 0, 0, 10)])]);
    let bad = t.path().join("bad.VIP");
    let bytes = fs::read(&good).unwrap();
    fs::write(&bad, &bytes[..bytes.len() - 100]).unwrap(); // last chunk now overruns
    let o = t.path().join("out");
    let out = run(&[&bad, &good, Path::new("-o"), &o]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("truncated or corrupt"));
    assert!(!o.join("bad").exists() && !o.join("bad.partial").exists());
    assert!(o.join("song/00_T.wav").exists());
}

#[test]
fn refuses_to_overwrite_existing_output() {
    let (t, v) = project(44100, &[("T", vec![obj(0, 0, 0, 10)])]);
    assert!(run(&[&v]).status.success());
    let out = run(&[&v]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already exists"));
    assert!(t.path().join("song_stems/00_T.wav").exists());
}

#[test]
fn list_shows_fields_and_writes_nothing() {
    let mut m = obj(0, 44100, 88200, 4410);
    m.flags = 0x200180;
    m.pitch = Some(-12.0);
    m.name = "take7";
    let midi = obj(-1, 0, 0, 10); // no audio file
    let (t, v) = project(44100, &[("Voc", vec![m]), ("Midi", vec![midi])]);
    let out = run(&[&v, Path::new("--list")]);
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(
        s.contains("   2.000-   2.100s  src@   1.000s  g=1.000 fl=0x200180 p=-12"),
        "{s}"
    );
    assert!(s.contains("take7  MUTED"), "{s}");
    assert!(s.contains("no audio file"), "{s}");
    assert!(!t.path().join("song_stems").exists());
}

#[test]
fn rejects_bad_riff_sizes_and_stray_bytes_without_panicking() {
    let (t, good) = project(44100, &[("T", vec![obj(0, 0, 0, 10)])]);
    let bytes = fs::read(&good).unwrap();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "tiny",
            [&b"RIFF"[..], &2u32.to_le_bytes(), b"SEKD"].concat(),
        ),
        ("cut at chunk boundary", bytes[..bytes.len() - 4].to_vec()),
        ("stray bytes", {
            let mut b = bytes.clone();
            b.extend(b"LIST");
            let n = (b.len() - 8) as u32;
            b[4..8].copy_from_slice(&n.to_le_bytes());
            b
        }),
    ];
    for (name, b) in cases {
        let p = t.path().join(format!("{name}.VIP"));
        fs::write(&p, b).unwrap();
        let out = run(&[&p, Path::new("--list")]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{name}: {err}");
        assert!(
            err.contains("ERROR") && !err.contains("panicked"),
            "{name}: {err}"
        );
    }
}

#[test]
fn reversed_object_bounds_are_a_problem_not_silence() {
    let mut rev = obj(0, 0, 10, 10);
    rev.len = -5;
    let (_t, v) = project(44100, &[("Ok", vec![obj(0, 0, 0, 10)]), ("Rev", vec![rev])]);
    let out = run(&[&v]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("reversed bounds"));
}
