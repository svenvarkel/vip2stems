mod fcpxml;
mod meta;
mod render;
mod resolve;
mod vip;

use anyhow::{Context, Result, bail};
use clap::Parser;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Extract per-track WAV stems from Samplitude .VIP projects.
///
/// Each stem holds the edit as Samplitude played it (source regions, positions, fades,
/// object gain, mutes, overlaps, pitch shift via `rubberband` if installed), without
/// plugins, faders, pan, buses or automation. All stems start at project time 0.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// One or more .VIP files
    #[arg(required = true)]
    vips: Vec<PathBuf>,
    /// Write stems to DIR/<project>/ instead of <project>_stems/ next to each VIP
    #[arg(short, long, value_name = "DIR")]
    out_dir: Option<PathBuf>,
    /// Print tracks and objects, render nothing
    #[arg(long)]
    list: bool,
    /// Extra directory to search for source WAVs (repeatable). The VIP's folder is always searched.
    #[arg(long = "search", value_name = "DIR")]
    search: Vec<PathBuf>,
}

fn which(bin: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(bin))
        .find(|p| p.is_file())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let rubberband = which("rubberband");
    let mut clean = true;
    for vip in &cli.vips {
        match process(vip, &cli, rubberband.as_deref()) {
            Ok(ok) => clean &= ok,
            Err(e) => {
                eprintln!("ERROR {}: {e:#}", vip.display());
                clean = false;
            }
        }
    }
    if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn secs(samples: i64, sr: u32) -> f64 {
    samples as f64 / sr as f64
}

fn print_list(p: &vip::Project) {
    println!("sample rate {} Hz", p.sample_rate);
    for t in p
        .tracks
        .iter()
        .filter(|t| !t.objects.is_empty() || !t.no_audio.is_empty())
    {
        println!("{:2} {}", t.idx, t.name);
        for n in &t.no_audio {
            println!("    (no audio file: MIDI/empty object '{n}')");
        }
        let mut objs = t.objects.clone();
        objs.sort_by_key(|o| o.tl0);
        for o in objs {
            println!(
                "    {:8.3}-{:8.3}s  src@{:8.3}s  g={:.3} fl={:#x} p={:+} fi={} fo={}  {}{}",
                secs(o.tl0, p.sample_rate),
                secs(o.tl1, p.sample_rate),
                secs(o.src0, p.sample_rate),
                o.gain(),
                o.flags,
                o.pitch,
                o.fade_in,
                o.fade_out,
                o.name,
                if o.muted() { "  MUTED" } else { "" }
            );
        }
    }
}

fn sanitize(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "track".into() } else { s }
}

/// Returns Ok(false) when stems were written but some sources were missing or unreadable.
fn process(vip_path: &Path, cli: &Cli, rubberband: Option<&Path>) -> Result<bool> {
    let bytes = std::fs::read(vip_path).context("read VIP")?;
    let proj = vip::parse(&bytes).context("parse VIP")?;
    if cli.list {
        println!("== {}", vip_path.display());
        print_list(&proj);
        return Ok(true);
    }

    let vip_dir = vip_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stem = vip_path
        .file_stem()
        .context("VIP has no file name")?
        .to_string_lossy();
    let target = match &cli.out_dir {
        Some(o) => o.join(&*stem),
        None => vip_dir.join(format!("{stem}_stems")),
    };
    let partial = PathBuf::from(format!("{}.partial", target.display()));
    if target.exists() {
        bail!(
            "{} already exists; delete it or pick another -o",
            target.display()
        );
    }
    if partial.exists() {
        bail!(
            "{} is left over from an interrupted run; delete it and retry",
            partial.display()
        );
    }

    let mut roots = vec![vip_dir.to_path_buf()];
    roots.extend(cli.search.iter().cloned());
    let resolver = resolve::Resolver::new(&roots);
    let ctx = render::Ctx {
        resolver: &resolver,
        sample_rate: proj.sample_rate,
        length: render::playable_end(&proj.tracks).max(0) as usize,
        rubberband,
    };
    let mut rep = render::Report::default();

    eprintln!("== {} -> {}", vip_path.display(), target.display());
    if let Some(parent) = partial.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    // exclusive: a concurrent run on the same output fails here instead of sharing the dir
    std::fs::create_dir(&partial).with_context(|| format!("create {}", partial.display()))?;
    let mut written = 0;
    let mut lines = Vec::new();
    for t in &proj.tracks {
        for n in &t.no_audio {
            rep.notes.insert(format!(
                "track {} '{}': object '{n}' has no audio file (MIDI/empty), skipped",
                t.idx, t.name
            ));
        }
        if t.objects.is_empty() && t.no_audio.is_empty() {
            continue;
        }
        let mut line = meta::TrackLine {
            idx: t.idx,
            name: t.name.clone(),
            file: None,
            channels: 0,
            rendered: 0,
            muted: t.objects.iter().filter(|o| o.muted()).count(),
            no_audio: t.no_audio.len(),
        };
        // a track whose sources are all missing gives no stem rather than a silent file
        if let Some(s) = render::render_track(t, &ctx, &mut rep)?.filter(|s| s.objects > 0) {
            let fname = format!("{:02}_{}.wav", t.idx, sanitize(&t.name));
            let file = partial.join(&fname);
            // shortcut: no RF64 output; add it if a >3.4 h stereo stem ever shows up
            if render::fits_wav(s.data.len()) {
                render::write_wav(&file, s.channels, proj.sample_rate, &s.data)?;
                eprintln!("   {fname} ({} ch)", s.channels);
                written += 1;
                (line.file, line.channels, line.rendered) = (Some(fname), s.channels, s.objects);
            } else {
                rep.problems.insert(format!(
                    "{}: over the 4 GiB WAV limit, not written",
                    file.display()
                ));
            }
        }
        lines.push(line);
    }
    let txt = meta::project_txt(vip_path, &proj, ctx.length, &lines, &rep);
    std::fs::write(partial.join("project.txt"), txt).context("write project.txt")?;
    if written > 0 {
        // URLs name the final folder: it exists once the rename below succeeds
        let parent = target.parent().unwrap_or(Path::new("."));
        let dir = std::fs::canonicalize(parent)
            .with_context(|| format!("resolve {}", parent.display()))?
            .join(target.file_name().context("output has no name")?);
        let stems: Vec<_> = lines
            .iter()
            .filter_map(|l| {
                l.file.as_deref().map(|file| fcpxml::StemRef {
                    file,
                    channels: l.channels,
                })
            })
            .collect();
        let m = &proj.meta;
        let xml = fcpxml::fcpxml(
            &stem,
            proj.sample_rate,
            ctx.length,
            &dir,
            &stems,
            &m.markers,
        );
        std::fs::write(partial.join(format!("{stem}.fcpxml")), xml).context("write FCPXML")?;
        let mid = fcpxml::tempo_mid(
            m.tempo,
            m.time_sig,
            &m.markers,
            proj.sample_rate,
            ctx.length,
        );
        std::fs::write(partial.join("tempo.mid"), mid).context("write tempo.mid")?;
    }
    std::fs::rename(&partial, &target).context("finalize output dir")?;

    for n in &rep.notes {
        eprintln!("   note: {n}");
    }
    for p in &rep.problems {
        eprintln!("   PROBLEM: {p}");
    }
    eprintln!(
        "   {written} stems, {:.1}s, {} problem(s)",
        secs(ctx.length as i64, proj.sample_rate),
        rep.problems.len()
    );
    Ok(rep.problems.is_empty())
}
