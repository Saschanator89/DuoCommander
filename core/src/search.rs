//! Dateien nach Name und Inhalt suchen. Links werden nicht verfolgt.

use crate::error::describe;
use crate::transfer::{Control, Phase, TEMP_PREFIX};
use crate::{names, sys, viewer};
use regex::bytes::{Regex, RegexBuilder};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::SystemTime;

/// Mehr Treffer helfen niemandem und kosten nur Speicher.
pub const MAX_HITS: u64 = 50_000;

#[derive(Debug, Clone, Default)]
pub struct Query {
    pub root: PathBuf,
    /// Muster mit `*` und `?`, mehrere durch Semikolon getrennt. Ohne
    /// Platzhalter reicht ein Teil des Namens. Leer bedeutet alle.
    pub names: String,
    /// Text im Inhalt; leer bedeutet: nur nach Namen suchen.
    pub text: String,
    pub match_case: bool,
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub hits: u64,
    /// Ordner oder Dateien, die sich nicht lesen ließen.
    pub unreadable: u64,
    /// Nur in der Cloud vorhanden, Inhalt deshalb nicht durchsucht.
    pub cloud_only: u64,
    pub cancelled: bool,
    pub limited: bool,
}

pub fn run(query: &Query, ctl: &Control, found: &mut dyn FnMut(Hit)) -> Result<Summary, String> {
    let patterns: Vec<String> = query
        .names
        .split(';')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    let content = if query.text.is_empty() {
        None
    } else {
        Some(Content::new(&query.text, query.match_case)?)
    };
    let mut buffer = Vec::new();
    let mut out = Summary::default();
    let mut waiting = vec![query.root.clone()];
    while let Some(dir) = waiting.pop() {
        ctl.set_state(Phase::Working, &dir);
        let entries = match fs::read_dir(sys::long(&dir)) {
            Ok(e) => e,
            Err(e) if dir == query.root => return Err(describe(&e)),
            Err(_) => {
                out.unreadable += 1;
                continue;
            }
        };
        let mut folders = Vec::new();
        for entry in entries {
            if ctl.is_cancelled() {
                out.cancelled = true;
                return Ok(out);
            }
            let Ok((name, meta)) = entry.and_then(|e| Ok((e.file_name(), e.metadata()?))) else {
                out.unreadable += 1;
                continue;
            };
            let text = name.to_string_lossy();
            if text.starts_with(TEMP_PREFIX) {
                continue;
            }
            let path = dir.join(&name);
            let is_dir = sys::is_dir_like(&meta);
            ctl.items_done.fetch_add(1, Relaxed);
            let matches = patterns.is_empty() || patterns.iter().any(|p| names::matches_filter(&text, p));
            let hit = matches
                && match &content {
                    None => true,
                    Some(_) if is_dir || sys::is_link(&meta) => false,
                    // Lesen würde die Datei erst herunterladen.
                    Some(_) if sys::is_cloud_only(&meta) => {
                        out.cloud_only += 1;
                        false
                    }
                    Some(c) => match c.in_file(&path, &mut buffer, ctl) {
                        Ok(hit) => hit,
                        Err(_) if ctl.is_cancelled() => false,
                        Err(_) => {
                            out.unreadable += 1;
                            false
                        }
                    },
                };
            if meta.is_dir() && !sys::is_link(&meta) {
                folders.push(path.clone());
            }
            if hit {
                out.hits += 1;
                found(Hit {
                    path,
                    is_dir,
                    size: if is_dir { 0 } else { meta.len() },
                    modified: meta.modified().ok(),
                });
                if out.hits >= MAX_HITS {
                    out.limited = true;
                    return Ok(out);
                }
            }
        }
        waiting.extend(folders.into_iter().rev());
    }
    Ok(out)
}

/// Findet Text direkt in den Bytes, in UTF-8, UTF-16 und Windows-1252.
struct Content {
    regex: Regex,
    /// Längstmöglicher Treffer in Bytes.
    longest: usize,
}

impl Content {
    fn new(text: &str, match_case: bool) -> Result<Self, String> {
        let utf8 = |c: char| Some(c.to_string().into_bytes());
        let utf16 = |c: char| Some(c.encode_utf16(&mut [0; 2]).iter().flat_map(|u| u.to_le_bytes()).collect());
        let ansi = |c: char| (0..=255u8).find(|b| viewer::windows_1252(*b) == c).map(|b| vec![b]);
        let encoders: [&dyn Fn(char) -> Option<Vec<u8>>; 3] = [&utf8, &utf16, &ansi];
        let mut forms: Vec<String> = Vec::new();
        for encode in encoders {
            // Kann eine Kodierung ein Zeichen nicht darstellen, entfällt sie.
            let form: Option<String> = text.chars().map(|c| one_char(c, match_case, encode)).collect();
            if let Some(form) = form.filter(|f| !forms.contains(f)) {
                forms.push(form);
            }
        }
        let regex = RegexBuilder::new(&forms.join("|"))
            .unicode(false)
            .build()
            .map_err(|_| "Der Suchtext ist zu lang.".to_owned())?;
        Ok(Self {
            regex,
            longest: text.chars().count() * 4,
        })
    }

    fn in_file(&self, path: &Path, buffer: &mut Vec<u8>, ctl: &Control) -> io::Result<bool> {
        const BLOCK: usize = 1 << 20;
        let mut file = File::open(sys::long(path))?;
        buffer.resize(BLOCK + self.longest, 0);
        let mut kept = 0;
        loop {
            if ctl.is_cancelled() {
                return Ok(false);
            }
            let n = match file.read(&mut buffer[kept..]) {
                Ok(0) => return Ok(false),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let end = kept + n;
            if self.regex.is_match(&buffer[..end]) {
                return Ok(true);
            }
            // Das Ende aufheben, falls ein Treffer über die Blockgrenze geht.
            let keep = end.min(self.longest);
            buffer.copy_within(end - keep..end, 0);
            kept = keep;
        }
    }
}

fn one_char(c: char, match_case: bool, encode: &dyn Fn(char) -> Option<Vec<u8>>) -> Option<String> {
    let mut variants = vec![c];
    if !match_case {
        let (mut lower, mut upper) = (c.to_lowercase(), c.to_uppercase());
        for (first, second) in [(lower.next(), lower.next()), (upper.next(), upper.next())] {
            // „ß“ wird groß zu zwei Zeichen; das bleibt außen vor.
            if let (Some(v), None) = (first, second) {
                if !variants.contains(&v) {
                    variants.push(v);
                }
            }
        }
    }
    let bytes = |b: Vec<u8>| b.iter().map(|b| format!(r"\x{b:02X}")).collect::<String>();
    let forms: Vec<String> = variants.into_iter().filter_map(encode).map(bytes).collect();
    (!forms.is_empty()).then(|| format!("(?:{})", forms.join("|")))
}
