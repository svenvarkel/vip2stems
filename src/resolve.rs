//! Map the Windows source paths stored in a VIP to files on this machine.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub struct Resolver {
    by_name: HashMap<String, Vec<PathBuf>>,
}

fn key(s: &str) -> String {
    // NFC: macOS may store names decomposed, the VIP decodes to composed.
    s.nfc().collect::<String>().to_lowercase()
}

impl Resolver {
    /// Index every file under `roots`, skipping hidden dirs and our own output dirs.
    pub fn new(roots: &[PathBuf]) -> Self {
        let mut by_name: HashMap<String, Vec<PathBuf>> = HashMap::new();
        let mut stack: Vec<PathBuf> = roots.to_vec();
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                let name = e.file_name().to_string_lossy().into_owned();
                if ft.is_dir() {
                    if !(name.starts_with('.')
                        || name.ends_with("_stems")
                        || name.ends_with(".partial"))
                    {
                        stack.push(e.path());
                    }
                } else if ft.is_file() {
                    by_name.entry(key(&name)).or_default().push(e.path());
                }
            }
        }
        for v in by_name.values_mut() {
            // the same file reached via overlapping roots counts once
            v.iter_mut()
                .for_each(|p| *p = fs::canonicalize(&*p).unwrap_or_else(|_| p.clone()));
            v.sort();
            v.dedup();
        }
        Resolver { by_name }
    }

    /// Basename match (case/Unicode-insensitive). Ties are broken by how many trailing directory
    /// names match the original path; a remaining tie is an error, never a guess.
    pub fn resolve(&self, winpath: &str) -> Result<PathBuf, String> {
        let parts: Vec<String> = winpath
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .map(key)
            .collect();
        let base = parts.last().ok_or("empty path")?;
        let cands = self.by_name.get(base).ok_or("not found")?;
        if let [only] = cands.as_slice() {
            return Ok(only.clone());
        }
        let score = |p: &Path| {
            let comps: Vec<String> = p
                .components()
                .map(|c| key(&c.as_os_str().to_string_lossy()))
                .collect();
            comps
                .iter()
                .rev()
                .zip(parts.iter().rev())
                .take_while(|(a, b)| a == b)
                .count()
        };
        let mut scored: Vec<(usize, &PathBuf)> = cands.iter().map(|p| (score(p), p)).collect();
        scored.sort_by_key(|s| std::cmp::Reverse(s.0));
        if scored[0].0 > scored[1].0 {
            Ok(scored[0].1.clone())
        } else {
            Err(format!("ambiguous: {} files named like this", cands.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_and_ambiguous() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for p in [
            "a/take1.WAV",
            "a/x/dup.wav",
            "b/x/dup.wav",
            "a/y/near.wav",
            "b/z/near.wav",
        ] {
            fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
            fs::write(r.join(p), b"").unwrap();
        }
        let res = Resolver::new(&[r.to_path_buf(), r.join("a")]); // overlapping roots
        assert!(
            res.resolve(r"H:\old\TAKE1.wav")
                .unwrap()
                .ends_with("take1.WAV")
        );
        assert!(
            res.resolve(r"H:\old\x\dup.wav")
                .unwrap_err()
                .contains("ambiguous")
        );
        assert!(
            res.resolve(r"H:\proj\y\near.wav")
                .unwrap()
                .ends_with("a/y/near.wav")
        );
        assert_eq!(res.resolve(r"H:\nope.wav").unwrap_err(), "not found");
    }
}
