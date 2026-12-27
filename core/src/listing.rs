//! Ordner einlesen, sortieren, filtern und überwachen.

use crate::error::describe;
use crate::transfer::TEMP_PREFIX;
use crate::{names, sys};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::SystemTime;
use windows::core::PCWSTR;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Globalization::{
    LCMapStringEx, LCMAP_SORTKEY, NORM_IGNORECASE, SORT_DIGITSASNUMBERS,
};

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: OsString,
    /// Anzeigename; bei Ordnern vollständig, bei Dateien ohne Endung.
    pub stem: String,
    pub ext: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    key: Vec<u8>,
    ext_key: Vec<u8>,
}

impl Entry {
    pub fn new(
        name: OsString,
        is_dir: bool,
        is_link: bool,
        hidden: bool,
        size: u64,
        modified: Option<SystemTime>,
    ) -> Self {
        let text = name.to_string_lossy();
        let (stem, ext) = match text.rfind('.') {
            Some(i) if i > 0 && !is_dir => (&text[..i], &text[i + 1..]),
            _ => (&*text, ""),
        };
        Self {
            stem: stem.to_owned(),
            ext: ext.to_owned(),
            is_dir,
            is_link,
            hidden,
            size,
            modified,
            key: sort_key(&text),
            ext_key: sort_key(ext),
            name,
        }
    }
    pub fn display_name(&self) -> String {
        self.name.to_string_lossy().into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    #[default]
    Name,
    Ext,
    Size,
    Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Sort {
    pub column: Column,
    pub descending: bool,
}

pub fn read(path: &Path) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    for item in fs::read_dir(sys::long(path)).map_err(|e| describe(&e))? {
        // Einzelne unlesbare Einträge sollen nicht den ganzen Ordner sperren.
        let Ok(item) = item else { continue };
        let Ok(meta) = item.metadata() else { continue };
        let name = item.file_name();
        let text = name.to_string_lossy();
        if text.starts_with(TEMP_PREFIX) && text.ends_with(".tmp") {
            continue;
        }
        let is_dir = sys::is_dir_like(&meta);
        out.push(Entry::new(
            name,
            is_dir,
            sys::is_link(&meta),
            meta.file_attributes() & (sys::ATTR_HIDDEN | sys::ATTR_SYSTEM) != 0,
            if is_dir { 0 } else { meta.len() },
            meta.modified().ok(),
        ));
    }
    Ok(out)
}

/// Sortierschlüssel nach den Regeln der Windows-Sprache: Umlaute an der
/// richtigen Stelle, „Bild 2“ vor „Bild 10“.
fn sort_key(text: &str) -> Vec<u8> {
    if text.is_empty() {
        return Vec::new();
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let flags = LCMAP_SORTKEY | NORM_IGNORECASE.0 | SORT_DIGITSASNUMBERS.0;
    // Die Länge gilt bei Sortierschlüsseln in Bytes, der Puffer ist also
    // doppelt so groß wie nötig.
    let mut buffer = [0u16; 4096];
    let n = unsafe {
        LCMapStringEx(PCWSTR::null(), flags, &wide, Some(&mut buffer), None, None, LPARAM(0))
    };
    match usize::try_from(n) {
        Ok(n) if n > 0 => buffer
            .iter()
            .flat_map(|c| c.to_le_bytes())
            .take(n)
            .collect(),
        _ => text.to_lowercase().into_bytes(),
    }
}

/// Indizes der sichtbaren Einträge in Anzeigereihenfolge, Ordner zuerst.
pub fn view(entries: &[Entry], sort: Sort, filter: &str, show_hidden: bool) -> Vec<usize> {
    let filter = filter.to_lowercase();
    let mut out: Vec<usize> = (0..entries.len())
        .filter(|&i| {
            let e = &entries[i];
            (show_hidden || !e.hidden)
                && (filter.is_empty() || names::matches_filter(&e.display_name(), &filter))
        })
        .collect();
    out.sort_by(|&a, &b| compare(&entries[a], &entries[b], sort));
    out
}

fn compare(a: &Entry, b: &Entry, sort: Sort) -> Ordering {
    let by_name = || a.key.cmp(&b.key).then_with(|| a.name.cmp(&b.name));
    let directed = |o: Ordering| if sort.descending { o.reverse() } else { o };
    b.is_dir.cmp(&a.is_dir).then_with(|| match sort.column {
        Column::Name => directed(by_name()),
        Column::Ext => directed(a.ext_key.cmp(&b.ext_key)).then_with(by_name),
        Column::Size => directed(a.size.cmp(&b.size)).then_with(by_name),
        Column::Date => directed(a.modified.cmp(&b.modified)).then_with(by_name),
    })
}

/// Meldet Änderungen direkt in diesem Ordner, solange der Wert lebt.
pub struct FolderWatch {
    _watcher: RecommendedWatcher,
}

pub fn watch(path: &Path, on_change: impl Fn() + Send + 'static) -> Option<FolderWatch> {
    let mut watcher = notify::recommended_watcher(move |_event| on_change()).ok()?;
    watcher.watch(&sys::long(path), RecursiveMode::NonRecursive).ok()?;
    Some(FolderWatch { _watcher: watcher })
}
