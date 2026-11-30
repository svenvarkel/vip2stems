//! Sidecars for importing the stems into a DAW: an FCPXML timeline (Logic Pro: File > Import >
//! Final Cut Pro XML) and a tempo/marker MIDI file, since FCPXML has no tempo.
//!
//! The FCPXML copies the structure Logic Pro 13 itself exports (version 1.8, a compound `media`
//! whose gap holds one `clip` per track on lanes -1, -2, ...), so Logic maps every stem to a track.

use crate::vip::Marker;
use std::fmt::Write;
use std::path::Path;

pub struct StemRef<'a> {
    pub file: &'a str,
    pub channels: u16,
}

fn esc(s: &str) -> String {
    // XML 1.0 forbids most control characters even when escaped
    s.replace(
        |c: char| c.is_control() && !matches!(c, '\t' | '\n' | '\r'),
        "",
    )
    .replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;")
    .replace('"', "&quot;")
}

/// `file://` URL with every byte outside the unreserved set and `/` percent-encoded.
pub fn file_url(path: &Path) -> String {
    let p = path.to_string_lossy();
    // Windows: `\\?\C:\x` -> `/C:/x`; shortcut: UNC shares are not mapped to a URL host
    #[cfg(windows)]
    let p = std::borrow::Cow::<str>::Owned({
        let s = p.strip_prefix(r"\\?\").unwrap_or(&p).replace('\\', "/");
        if s.starts_with('/') {
            s
        } else {
            format!("/{s}")
        }
    });
    let mut u = String::from("file://");
    for &b in p.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            u.push(b as char);
        } else {
            let _ = write!(u, "%{b:02X}");
        }
    }
    u
}

/// Markers inside the stems, the only ones either sidecar can place.
fn in_range(markers: &[Marker], length: usize) -> impl Iterator<Item = &Marker> {
    markers
        .iter()
        .filter(move |m| m.pos >= 0 && (m.pos as u64) < length as u64)
}

pub fn fcpxml(
    name: &str,
    sr: u32,
    length: usize,
    dir: &Path,
    stems: &[StemRef],
    markers: &[Marker],
) -> String {
    let d = format!("{length}/{sr}s");
    let rate = match sr {
        32000 => " audioRate=\"32k\"",
        44100 => " audioRate=\"44.1k\"",
        48000 => " audioRate=\"48k\"",
        88200 => " audioRate=\"88.2k\"",
        96000 => " audioRate=\"96k\"",
        176400 => " audioRate=\"176.4k\"",
        192000 => " audioRate=\"192k\"",
        _ => "",
    };
    let name = esc(name);
    let mut s = String::new();
    let _ = writeln!(s, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(s, "<fcpxml version=\"1.8\">");
    let _ = writeln!(s, "    <resources>");
    let _ = writeln!(
        s,
        "        <format id=\"r1\" name=\"FFVideoFormat720p25\" frameDuration=\"100/2500s\" width=\"1280\" height=\"720\"/>"
    );
    let _ = writeln!(
        s,
        "        <format id=\"r2\" name=\"FFVideoFormatRateUndefined\"/>"
    );
    let _ = writeln!(s, "        <media id=\"r3\" name=\"{name}\">");
    let _ = writeln!(
        s,
        "            <sequence format=\"r1\" duration=\"{d}\" tcStart=\"3600s\" tcFormat=\"NDF\"{rate}>"
    );
    let _ = writeln!(s, "                <spine>");
    let _ = writeln!(s, "                    <gap name=\"Gap\" duration=\"{d}\">");
    for (i, st) in stems.iter().enumerate() {
        let f = esc(st.file);
        let _ = writeln!(
            s,
            "                        <clip name=\"{f}\" lane=\"-{}\" offset=\"0s\" duration=\"{d}\" format=\"r2\">",
            i + 1
        );
        let _ = writeln!(
            s,
            "                            <audio ref=\"a{}\" duration=\"{d}\"/>",
            i + 1
        );
        let _ = writeln!(s, "                        </clip>");
    }
    for m in in_range(markers, length) {
        let _ = writeln!(
            s,
            "                        <marker start=\"{}/{sr}s\" duration=\"1/{sr}s\" value=\"{}\"/>",
            m.pos,
            esc(&m.name)
        );
    }
    let _ = writeln!(s, "                    </gap>");
    let _ = writeln!(s, "                </spine>");
    let _ = writeln!(s, "            </sequence>");
    let _ = writeln!(s, "        </media>");
    for (i, st) in stems.iter().enumerate() {
        let _ = writeln!(
            s,
            "        <asset id=\"a{}\" name=\"{}\" src=\"{}\" start=\"0s\" duration=\"{d}\" hasAudio=\"1\" audioSources=\"1\" audioChannels=\"{}\" audioRate=\"{sr}\"/>",
            i + 1,
            esc(st.file),
            esc(&file_url(&dir.join(st.file))),
            st.channels
        );
    }
    let _ = writeln!(s, "    </resources>");
    let _ = writeln!(s, "    <library>");
    let _ = writeln!(s, "        <event name=\"{name}\">");
    let _ = writeln!(
        s,
        "            <ref-clip name=\"{name}\" ref=\"r3\" duration=\"{d}\"/>"
    );
    let _ = writeln!(s, "        </event>");
    let _ = writeln!(s, "    </library>");
    let _ = writeln!(s, "</fcpxml>");
    s
}

fn vlq(out: &mut Vec<u8>, mut v: u32) {
    let mut buf = [0u8; 5];
    let mut i = 4;
    buf[i] = (v & 0x7f) as u8;
    v >>= 7;
    while v > 0 {
        i -= 1;
        buf[i] = (v & 0x7f) as u8 | 0x80;
        v >>= 7;
    }
    out.extend_from_slice(&buf[i..]);
}

fn meta_event(out: &mut Vec<u8>, delta: u32, kind: u8, data: &[u8]) {
    vlq(out, delta);
    out.extend_from_slice(&[0xff, kind]);
    vlq(out, data.len() as u32);
    out.extend_from_slice(data);
}

const PPQ: u16 = 480;

/// Standard MIDI file (type 0) holding only tempo, time signature and markers.
/// No tempo → 120 BPM, no time signature → 4/4, as a DAW would assume.
pub fn tempo_mid(
    bpm: Option<f32>,
    time_sig: Option<(i32, i32)>,
    markers: &[Marker],
    sr: u32,
    length: usize,
) -> Vec<u8> {
    // the 24-bit tempo field cannot hold less than ~3.58 BPM
    let bpm = (bpm.unwrap_or(120.0) as f64).max(4.0);
    let (num, den) = time_sig.unwrap_or((4, 4));
    let mut t = Vec::new();
    let us = (60_000_000.0 / bpm).round() as u32;
    meta_event(&mut t, 0, 0x51, &us.to_be_bytes()[1..]);
    // the parser only accepts power-of-two denominators up to 64
    let den_pow = den.max(1).trailing_zeros() as u8;
    meta_event(&mut t, 0, 0x58, &[num as u8, den_pow, 24, 8]);
    let mut last = 0u32;
    for m in in_range(markers, length) {
        let tick = (m.pos as f64 / sr as f64 * bpm / 60.0 * PPQ as f64).round() as u32;
        meta_event(&mut t, tick.saturating_sub(last), 0x06, m.name.as_bytes());
        last = tick;
    }
    meta_event(&mut t, 0, 0x2f, &[]);

    let mut f = Vec::new();
    f.extend_from_slice(b"MThd");
    f.extend_from_slice(&6u32.to_be_bytes());
    f.extend_from_slice(&[0, 0, 0, 1]);
    f.extend_from_slice(&PPQ.to_be_bytes());
    f.extend_from_slice(b"MTrk");
    f.extend_from_slice(&(t.len() as u32).to_be_bytes());
    f.extend_from_slice(&t);
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(pos: i64, name: &str) -> Marker {
        Marker {
            pos,
            name: name.into(),
            flags: 0,
        }
    }

    #[test]
    fn url_encodes_space_bang_and_unicode() {
        assert_eq!(
            file_url(Path::new("/a b/Ära!/x.wav")),
            "file:///a%20b/%C3%84ra%21/x.wav"
        );
        // NFD stays NFD: the bytes on disk are what the URL must name
        assert_eq!(file_url(Path::new("/A\u{308}")), "file:///A%CC%88");
    }

    #[test]
    fn tiny_tempo_is_clamped_not_wrapped() {
        let f = tempo_mid(Some(1.0), None, &[], 44100, 0);
        assert_eq!(&f[26..29], &15_000_000u32.to_be_bytes()[1..]);
    }

    #[test]
    fn vlq_matches_smf_spec_examples() {
        for (v, want) in [
            (0u32, vec![0x00]),
            (0x7f, vec![0x7f]),
            (0x80, vec![0x81, 0x00]),
            (0x2000, vec![0xc0, 0x00]),
            (0x0fff_ffff, vec![0xff, 0xff, 0xff, 0x7f]),
        ] {
            let mut o = Vec::new();
            vlq(&mut o, v);
            assert_eq!(o, want, "{v:#x}");
        }
    }

    #[test]
    fn tempo_mid_bytes() {
        // 120 BPM at 44.1 kHz: one beat = 22050 samples = 480 ticks
        let m = [mk(-5, "pre"), mk(22050, "Ä"), mk(44100, "end")];
        let f = tempo_mid(Some(120.0), Some((3, 8)), &m, 44100, 44100);
        let trk = [
            0x00, 0xff, 0x51, 0x03, 0x07, 0xa1, 0x20, // 500000 us
            0x00, 0xff, 0x58, 0x04, 3, 3, 24, 8, // 3/8
            0x83, 0x60, 0xff, 0x06, 0x02, 0xc3, 0x84, // 480 ticks, "Ä"
            0x00, 0xff, 0x2f, 0x00,
        ];
        let mut want = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        want.extend_from_slice(&(trk.len() as u32).to_be_bytes());
        want.extend_from_slice(&trk);
        assert_eq!(f, want);
    }

    #[test]
    fn fcpxml_escapes_and_drops_out_of_range_markers() {
        let s = fcpxml(
            "a&b",
            44100,
            100,
            Path::new("/x"),
            &[StemRef {
                file: "00_K<k.wav",
                channels: 2,
            }],
            &[
                mk(-1, "neg"),
                mk(0, "ze\u{7}ro"),
                mk(99, "last"),
                mk(100, "end"),
            ],
        );
        assert!(s.contains("<media id=\"r3\" name=\"a&amp;b\">"));
        assert!(s.contains("name=\"00_K&lt;k.wav\" lane=\"-1\""));
        assert!(s.contains("src=\"file:///x/00_K%3Ck.wav\""));
        assert!(s.contains("start=\"0/44100s\" duration=\"1/44100s\" value=\"zero\""));
        assert!(s.contains("value=\"last\""));
        assert!(!s.contains("neg") && !s.contains("value=\"end\""));
    }
}
