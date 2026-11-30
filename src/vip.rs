//! Samplitude .VIP parser (RIFF form 'SEKD'). Layout was reverse-engineered and holds for the
//! objc variants seen so far (368/408/416/456 bytes, roughly Samplitude 6–11).

use anyhow::{Context, Result, bail};
use encoding_rs::WINDOWS_1257;

/// Object flag bit that means "muted". Checked against a reference mixdown.
pub const MUTE_FLAG: u32 = 0x80;
const OBJC_MIN: usize = 290; // last field we read: name at 204..290

#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    /// Original (Windows) path of the source file.
    pub file: String,
    pub name: String,
    pub src0: i64,
    pub src1: i64,
    pub tl0: i64,
    pub tl1: i64,
    pub fade_in: i64,
    pub fade_out: i64,
    /// Raw gain, 65535 = unity.
    pub gain_raw: i32,
    pub flags: u32,
    /// Pitch shift in semitones (object AUFX "pitch factor").
    pub pitch: f32,
    /// Time-stretch factor (object AUFX "tempo factor"), 1.0 = none.
    pub tempo: f32,
}

impl Object {
    pub fn muted(&self) -> bool {
        self.flags & MUTE_FLAG != 0
    }
    pub fn gain(&self) -> f32 {
        (self.gain_raw as f64 / 65535.0) as f32
    }
}

#[derive(Debug)]
pub struct Track {
    pub idx: usize,
    pub name: String,
    pub objects: Vec<Object>,
    /// Names of objects without an audio file (MIDI, empty placeholders).
    pub no_audio: Vec<String>,
}

/// Object flags on markers that mean punch in / punch out (not musical markers).
pub const PUNCH_FLAGS: u32 = 0x2000 | 0x4000;

#[derive(Debug)]
pub struct Marker {
    pub pos: i64,
    pub name: String,
    pub flags: u32,
}

/// Descriptive project data. Parsed leniently: a short or odd field is skipped, never fatal.
#[derive(Debug, Default)]
pub struct Meta {
    /// RIFF INFO tags (fourcc, value), in file order.
    pub info: Vec<(String, String)>,
    pub tempo: Option<f32>,
    pub time_sig: Option<(i32, i32)>,
    /// BWF bext origination date/time from the `broa` chunk.
    pub origination: Option<String>,
    /// Named markers sorted by position, punch in/out excluded.
    pub markers: Vec<Marker>,
}

#[derive(Debug)]
pub struct Project {
    pub sample_rate: u32,
    pub tracks: Vec<Track>,
    pub meta: Meta,
}

struct Chunk<'a> {
    id: [u8; 4],
    body: &'a [u8],
}

impl Chunk<'_> {
    fn list_type(&self) -> Option<&[u8]> {
        (&self.id == b"LIST" && self.body.len() >= 4).then(|| &self.body[..4])
    }
    fn list_body(&self) -> &[u8] {
        &self.body[4..]
    }
}

/// Split a byte range into RIFF chunks. A chunk that overruns its parent is a structural error.
fn chunks(d: &[u8]) -> Result<Vec<Chunk<'_>>> {
    let mut out = Vec::new();
    let mut o = 0usize;
    while o + 8 <= d.len() {
        let id: [u8; 4] = d[o..o + 4].try_into().unwrap();
        let sz = u32::from_le_bytes(d[o + 4..o + 8].try_into().unwrap()) as usize;
        let b = o + 8;
        let e = b
            .checked_add(sz)
            .filter(|&e| e <= d.len())
            .with_context(|| {
                format!(
                    "chunk '{}' at +{o:#x} ({sz} bytes) overruns its parent",
                    fourcc(&id)
                )
            })?;
        out.push(Chunk { id, body: &d[b..e] });
        o = e + (sz & 1);
    }
    // o may be one past the end when an odd last chunk has no pad byte
    if o < d.len() {
        bail!(
            "{} stray bytes after the last chunk at +{o:#x}",
            d.len() - o
        );
    }
    Ok(out)
}

fn fourcc(id: &[u8; 4]) -> String {
    String::from_utf8_lossy(id).into_owned()
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    WINDOWS_1257
        .decode_without_bom_handling(&b[..end])
        .0
        .into_owned()
}

fn i32_at(b: &[u8], o: usize) -> Result<i32> {
    b.get(o..o + 4)
        .map(|s| i32::from_le_bytes(s.try_into().unwrap()))
        .with_context(|| format!("field @{o} beyond chunk end ({} bytes)", b.len()))
}

fn f32_at(b: &[u8], o: usize) -> Result<f32> {
    Ok(f32::from_bits(i32_at(b, o)? as u32))
}

pub fn parse(d: &[u8]) -> Result<Project> {
    if d.len() < 12 || &d[0..4] != b"RIFF" || &d[8..12] != b"SEKD" {
        bail!("not a Samplitude VIP (RIFF/SEKD header missing)");
    }
    let riff_end = 8 + u32::from_le_bytes(d[4..8].try_into().unwrap()) as usize;
    if riff_end < 12 || riff_end > d.len() {
        bail!(
            "RIFF size says {riff_end} bytes, file has {} (truncated or corrupt)",
            d.len()
        );
    }
    let top = chunks(&d[12..riff_end])?;

    let mut sample_rate = None;
    let mut phys = Vec::new();
    for c in &top {
        if &c.id == b"SVIP" {
            sample_rate = Some(i32_at(c.body, 16).context("SVIP header")? as u32);
        }
        if c.list_type() == Some(b"phys") {
            for f in chunks(c.list_body())? {
                if &f.id == b"file" {
                    let p = f
                        .body
                        .get(260..520)
                        .context("phys/file entry shorter than 520 bytes")?;
                    phys.push(cstr(p));
                }
            }
        }
    }
    let sample_rate = match sample_rate {
        Some(sr) if (8000..=384_000).contains(&sr) => sr,
        other => bail!("implausible or missing sample rate in SVIP header: {other:?}"),
    };

    let mut tracks = Vec::new();
    for c in top.iter().filter(|c| c.list_type() == Some(b"trks")) {
        let trcks = chunks(c.list_body())?;
        for (idx, t) in trcks
            .iter()
            .filter(|t| t.list_type() == Some(b"trck"))
            .enumerate()
        {
            tracks.push(parse_track(idx, t, &phys).with_context(|| format!("track #{idx}"))?);
        }
    }
    Ok(Project {
        sample_rate,
        tracks,
        meta: parse_meta(&top),
    })
}

/// PROI: +24/+28 time signature, +32 f32 tempo. crsr: @0 position, @8 flags, name 12..76.
/// broa: BWF bext, date at +320, time at +330. Verified on the corpus; see docs/.
fn parse_meta(top: &[Chunk]) -> Meta {
    let mut m = Meta::default();
    for c in top {
        match (&c.id, c.list_type()) {
            (b"PROI", _) => {
                if let Ok(t) = f32_at(c.body, 32)
                    && t.is_finite()
                    && (1.0..=1000.0).contains(&t)
                {
                    m.tempo = Some(t);
                }
                if let (Ok(n), Ok(d)) = (i32_at(c.body, 24), i32_at(c.body, 28))
                    && (1..=64).contains(&n)
                    && [1, 2, 4, 8, 16, 32, 64].contains(&d)
                {
                    m.time_sig = Some((n, d));
                }
            }
            (b"broa", _) => {
                if let Some(b) = c.body.get(320..338) {
                    let s = String::from_utf8_lossy(b).replace('\0', "");
                    // YYYY-MM-DDHH:MM:SS
                    let shape = |i: usize, c: u8| s.as_bytes().get(i) == Some(&c);
                    if s.len() == 18
                        && s.is_ascii()
                        && shape(4, b'-')
                        && shape(7, b'-')
                        && shape(12, b':')
                        && shape(15, b':')
                    {
                        m.origination = Some(format!("{} {}", &s[..10], &s[10..]));
                    }
                }
            }
            (_, Some(b"INFO")) => {
                for t in chunks(c.list_body()).unwrap_or_default() {
                    let v = cstr(t.body).trim().to_string();
                    if !v.is_empty() {
                        m.info.push((fourcc(&t.id), v));
                    }
                }
            }
            (_, Some(b"crss")) => {
                for k in chunks(c.list_body()).unwrap_or_default() {
                    if &k.id != b"crsr" || k.body.len() < 76 {
                        continue;
                    }
                    let (Ok(pos), Ok(flags)) = (i32_at(k.body, 0), i32_at(k.body, 8)) else {
                        continue;
                    };
                    let name = cstr(&k.body[12..76]).trim().to_string();
                    if !name.is_empty() && flags as u32 & PUNCH_FLAGS == 0 {
                        m.markers.push(Marker {
                            pos: pos.into(),
                            name,
                            flags: flags as u32,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    m.markers.sort_by_key(|k| k.pos);
    m
}

fn parse_track(idx: usize, t: &Chunk, phys: &[String]) -> Result<Track> {
    let mut name = String::new();
    let mut objects = Vec::new();
    let mut no_audio = Vec::new();
    for k in chunks(t.list_body())? {
        if &k.id == b"trci" {
            name = cstr(k.body.get(44..88).context("trci shorter than 88 bytes")?);
        }
        if k.list_type() == Some(b"objs") {
            // Each objc is followed by its own sub-chunks (oequ, ocmp, LIST AUFX, orul, ...).
            let mut current: Option<usize> = None; // sub-chunks belong to the preceding objc
            for oc in chunks(k.list_body())? {
                if &oc.id == b"objc" {
                    current = match parse_objc(oc.body, phys)? {
                        Some(o) => {
                            objects.push(o);
                            Some(objects.len() - 1)
                        }
                        None => {
                            no_audio.push(cstr(&oc.body[204..290]));
                            None
                        }
                    };
                } else if oc.list_type().is_some()
                    && let Some(i) = current
                {
                    scan_afxp(oc.list_body(), &mut objects[i], 0)?;
                }
            }
        }
    }
    Ok(Track {
        idx,
        name,
        objects,
        no_audio,
    })
}

/// `None` for objects without an audio file (file index 0xFFFFFFFF: MIDI or empty objects).
fn parse_objc(b: &[u8], phys: &[String]) -> Result<Option<Object>> {
    if b.len() < OBJC_MIN {
        bail!("objc is {} bytes, expected at least {OBJC_MIN}", b.len());
    }
    let i = |o| i32_at(b, o).map(i64::from);
    let fidx = i32_at(b, 0)? as u32;
    if fidx == u32::MAX {
        return Ok(None);
    }
    let fidx = fidx as usize;
    let file = phys
        .get(fidx)
        .with_context(|| {
            format!(
                "object references file #{fidx}, project lists {}",
                phys.len()
            )
        })?
        .clone();
    Ok(Some(Object {
        file,
        name: cstr(&b[204..290]),
        src0: i(8)?,
        src1: i(12)?,
        tl0: i(16)?,
        tl1: i(24)?,
        fade_in: i(72)?,
        fade_out: i(80)?,
        gain_raw: i32_at(b, 88)?,
        flags: i32_at(b, 48)? as u32,
        pitch: 0.0,
        tempo: 1.0,
    }))
}

/// AFXP (44 B): u32 id, name[20] at +4, f32 value at +36. Nested inside LIST AFXE/AFXD.
fn scan_afxp(list_body: &[u8], o: &mut Object, depth: u32) -> Result<()> {
    if depth > 32 {
        bail!("effect lists nested deeper than 32 levels");
    }
    for c in chunks(list_body)? {
        if &c.id == b"AFXP" && c.body.len() >= 40 {
            match cstr(&c.body[4..24]).as_str() {
                "pitch factor" => o.pitch = f32_at(c.body, 36)?,
                "tempo factor" => o.tempo = f32_at(c.body, 36)?,
                _ => {}
            }
        } else if c.list_type().is_some() {
            scan_afxp(c.list_body(), o, depth + 1)?;
        }
    }
    Ok(())
}
