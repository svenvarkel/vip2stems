//! `project.txt`: human-readable project metadata written next to the stems.

use crate::render::Report;
use crate::vip::Project;
use std::fmt::Write;
use std::path::Path;

/// One line of the track table. `file` is `None` when the track produced no stem.
pub struct TrackLine {
    pub idx: usize,
    pub name: String,
    pub file: Option<String>,
    pub channels: u16,
    pub rendered: usize,
    pub muted: usize,
    pub no_audio: usize,
}

fn info_label(tag: &str) -> &str {
    match tag {
        "INAM" => "Title",
        "IART" => "Artist",
        "IENG" => "Engineer",
        "ICMT" => "Comment",
        "ICOP" => "Copyright",
        "ITCH" => "Technician",
        "ICRD" => "Created",
        "IPRD" => "Album",
        "IGNR" => "Genre",
        "ISFT" => "Software",
        other => other,
    }
}

/// `m:ss.mmm`, with a leading `-` for positions before project time 0.
pub fn clock(samples: i64, sr: u32) -> String {
    let ms = (samples.unsigned_abs() as f64 * 1000.0 / sr as f64).round() as u64;
    let sign = if samples < 0 { "-" } else { "" };
    format!(
        "{sign}{}:{:02}.{:03}",
        ms / 60_000,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub fn project_txt(
    vip: &Path,
    p: &Project,
    length: usize,
    tracks: &[TrackLine],
    rep: &Report,
) -> String {
    let mut s = String::new();
    let m = &p.meta;
    let name = vip
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let full = std::fs::canonicalize(vip).unwrap_or_else(|_| vip.to_path_buf());
    // writeln! to a String cannot fail
    let _ = writeln!(s, "Samplitude project: {name}");
    let _ = writeln!(s, "Source:             {}", full.display());
    let _ = writeln!(
        s,
        "Extracted by:       vip2stems {}",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(s);

    for (tag, v) in &m.info {
        let _ = writeln!(s, "{:<20}{v}", format!("{}:", info_label(tag)));
    }
    if let Some(o) = &m.origination {
        let _ = writeln!(s, "BWF origination:    {o}");
    }
    if !m.info.is_empty() || m.origination.is_some() {
        let _ = writeln!(s);
    }

    let _ = writeln!(s, "Sample rate:        {} Hz", p.sample_rate);
    if let Some(t) = m.tempo {
        let default = if t == 120.0 {
            "  (Samplitude default; may never have been set)"
        } else {
            ""
        };
        let _ = writeln!(s, "Tempo:              {t:.3} BPM{default}");
    }
    if let Some((n, d)) = m.time_sig {
        let _ = writeln!(s, "Time signature:     {n}/{d}");
    }
    let _ = writeln!(
        s,
        "Stem length:        {} ({length} samples)",
        clock(length as i64, p.sample_rate)
    );
    let _ = writeln!(s, "Stems start at project time 0:00.000.");

    if !m.markers.is_empty() {
        let _ = writeln!(s, "\nMarkers");
        for k in &m.markers {
            let flags = if k.flags != 0 {
                format!("  [flags {:#x}]", k.flags)
            } else {
                String::new()
            };
            let _ = writeln!(
                s,
                "  {:>10}  {:>10}  {}{flags}",
                clock(k.pos, p.sample_rate),
                k.pos,
                k.name
            );
        }
    }

    let _ = writeln!(s, "\nTracks");
    for t in tracks {
        let file = t.file.as_deref().unwrap_or("(no stem)");
        let ch = match (t.file.is_some(), t.channels) {
            (false, _) => "",
            (true, 1) => "mono",
            _ => "stereo",
        };
        let mut extra = Vec::new();
        if t.muted > 0 {
            extra.push(format!("{} muted", t.muted));
        }
        if t.no_audio > 0 {
            extra.push(format!("{} MIDI/empty", t.no_audio));
        }
        let extra = if extra.is_empty() {
            String::new()
        } else {
            format!(", {}", extra.join(", "))
        };
        let _ = writeln!(
            s,
            "  {:2}  {:<22} {:<12} {:<6} {} object(s){extra}",
            t.idx, file, t.name, ch, t.rendered
        );
    }

    if !rep.problems.is_empty() || !rep.notes.is_empty() {
        let _ = writeln!(s, "\nReport");
        rep.problems.iter().for_each(|x| {
            let _ = writeln!(s, "  PROBLEM: {x}");
        });
        rep.notes.iter().for_each(|x| {
            let _ = writeln!(s, "  note: {x}");
        });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats() {
        assert_eq!(clock(0, 44100), "0:00.000");
        assert_eq!(clock(204476, 44100), "0:04.637");
        assert_eq!(clock(13964812, 44100), "5:16.662");
        assert_eq!(clock(44100 * 3600, 44100), "60:00.000");
        assert_eq!(clock(-22050, 44100), "-0:00.500");
    }
}
