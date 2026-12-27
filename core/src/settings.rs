//! Einstellungen in `%APPDATA%\DuoCommander\settings.toml`.

use crate::error::describe;
use crate::listing::Sort;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    pub show_hidden: bool,
    /// Programm für F4.
    pub editor: String,
    /// Anteil der linken Seite an der Breite.
    pub split: f32,
    pub window: [f32; 2],
    pub maximized: bool,
    /// 0 = links, 1 = rechts.
    pub active_side: usize,
    pub favorites: Vec<PathBuf>,
    pub left: Side,
    pub right: Side,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Side {
    pub active_tab: usize,
    pub tabs: Vec<TabState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    pub path: PathBuf,
    #[serde(default)]
    pub sort: Sort,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: true,
            show_hidden: false,
            editor: "notepad.exe".into(),
            split: 0.5,
            window: [1280.0, 780.0],
            maximized: false,
            active_side: 0,
            favorites: Vec::new(),
            left: Side::default(),
            right: Side::default(),
        }
    }
}

impl Settings {
    /// Wunsch des Nutzers: Das Programm beginnt immer links mit C: und rechts
    /// mit D:, je in einem Tab. Nur die Sortierung bleibt vom letzten Mal.
    pub fn start_at_drives(&mut self) {
        for (side, root) in [(&mut self.left, r"C:\"), (&mut self.right, r"D:\")] {
            let sort = side.tabs.get(side.active_tab).map(|t| t.sort).unwrap_or_default();
            *side = Side {
                active_tab: 0,
                tabs: vec![TabState { path: root.into(), sort }],
            };
        }
        self.active_side = 0;
    }
}

pub fn default_path() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("APPDATA")?);
    base.is_absolute()
        .then(|| base.join("DuoCommander").join("settings.toml"))
}

/// Lädt die Einstellungen. Eine beschädigte Datei wird gesichert statt
/// überschrieben; der zweite Wert enthält dann einen Hinweis.
pub fn load(path: &Path) -> (Settings, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (Settings::default(), None),
        Err(e) => {
            let note = format!("Die Einstellungen ließen sich nicht lesen. {}", describe(&e));
            return (Settings::default(), Some(note));
        }
    };
    match toml::from_str::<Settings>(&text) {
        Ok(mut s) => {
            s.split = if s.split.is_finite() { s.split.clamp(0.1, 0.9) } else { 0.5 };
            for v in &mut s.window {
                *v = if v.is_finite() { v.clamp(400.0, 10_000.0) } else { 800.0 };
            }
            s.active_side = s.active_side.min(1);
            (s, None)
        }
        Err(_) => {
            let backup = path.with_extension("defekt.toml");
            let note = match fs::copy(path, &backup) {
                Ok(_) => format!(
                    "Die Einstellungsdatei war beschädigt. Es gelten Standardwerte, die alte Datei liegt unter {}.",
                    backup.display()
                ),
                Err(_) => "Die Einstellungsdatei war beschädigt. Es gelten Standardwerte.".into(),
            };
            (Settings::default(), Some(note))
        }
    }
}

pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    let text = toml::to_string_pretty(settings).map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("toml.tmp");
    let mut file = fs::File::create(&temp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, path)
}
