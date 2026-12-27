//! Namen prüfen, Umbenennen, Ordner anlegen, Muster vergleichen.

use crate::error::describe;
use crate::sys;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

/// Prüft einen einzelnen Datei- oder Ordnernamen nach den Windows-Regeln.
pub fn validate(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Bitte einen Namen eingeben.".into());
    }
    if name == "." || name == ".." {
        return Err("Dieser Name ist nicht erlaubt.".into());
    }
    if let Some(c) = name
        .chars()
        .find(|c| r#"<>:"/\|?*"#.contains(*c) || (*c as u32) < 32)
    {
        return Err(if (c as u32) < 32 {
            "Der Name enthält ein unsichtbares Steuerzeichen.".into()
        } else {
            format!("Das Zeichen {c} ist in Namen nicht erlaubt.")
        });
    }
    if name.ends_with(['.', ' ']) {
        return Err("Der Name darf nicht mit Punkt oder Leerzeichen enden.".into());
    }
    if name.encode_utf16().count() > 255 {
        return Err("Der Name ist zu lang (höchstens 255 Zeichen).".into());
    }
    let base = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |p: &str| {
        base.strip_prefix(p).is_some_and(|n| {
            matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        })
    };
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
    {
        return Err(format!("{base} ist ein von Windows reservierter Name."));
    }
    Ok(())
}

/// Benennt einen Eintrag im selben Ordner um. Überschreibt nie.
pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    validate(new_name)?;
    let parent = path
        .parent()
        .ok_or("Ein Laufwerk lässt sich hier nicht umbenennen.")?;
    let target = parent.join(new_name);
    // Reine Änderungen der Groß-/Kleinschreibung lässt Windows zu, alle
    // anderen vorhandenen Ziele führen zu einem Fehler.
    sys::rename(path, &target, false).map_err(|e| describe(&e))?;
    Ok(target)
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    validate(name)?;
    let target = parent.join(name);
    fs::create_dir(sys::long(&target)).map_err(|e| describe(&e))?;
    Ok(target)
}

/// Freier Name nach dem Muster `Bericht (2).txt`.
pub fn free_name(target: &Path, is_dir: bool) -> std::io::Result<PathBuf> {
    let name = target.file_name().unwrap_or_default();
    let (stem, ext): (&OsStr, Option<&OsStr>) = if is_dir {
        (name, None)
    } else {
        (target.file_stem().unwrap_or(name), target.extension())
    };
    for n in 2u32.. {
        let mut candidate = OsString::from(stem);
        candidate.push(format!(" ({n})"));
        if let Some(ext) = ext {
            candidate.push(".");
            candidate.push(ext);
        }
        let path = target.with_file_name(candidate);
        if !sys::exists(&path)? {
            return Ok(path);
        }
    }
    unreachable!("es gibt immer eine freie Nummer")
}

/// Schnellfilter: Teiltext ohne Groß-/Kleinschreibung, oder ein Muster, wenn
/// `*` oder `?` vorkommt. `filter` muss bereits kleingeschrieben sein.
pub fn matches_filter(name: &str, filter: &str) -> bool {
    let name = name.to_lowercase();
    if filter.contains(['*', '?']) {
        wildcard(&name, filter)
    } else {
        name.contains(filter)
    }
}

/// `*` steht für beliebig viele, `?` für genau ein Zeichen.
pub fn wildcard(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}
