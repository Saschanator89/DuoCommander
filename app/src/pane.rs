//! Zustand der Ordnerfenster und ihrer Tabs, ohne Zeichnen.

use crate::app::Msg;
use crate::theme;
use duo_core::listing::{self, Entry, FolderWatch, Sort};
use duo_core::settings::{self, TabState};
use duo_core::{archive, error, sys};
use eframe::egui;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Loaded {
    pub tab: u64,
    pub generation: u64,
    pub result: Result<Content, (PathBuf, String)>,
}

pub struct Content {
    path: PathBuf,
    entries: Vec<Entry>,
    watch: Option<FolderWatch>,
    select: Option<OsString>,
    pub east_asian: bool,
    archive: Option<(PathBuf, String)>,
}

pub struct Tab {
    pub id: u64,
    pub path: PathBuf,
    pub path_text: String,
    /// Steckt der Ordner in einem ZIP? Dann die Datei und der Pfad darin.
    pub archive: Option<(PathBuf, String)>,
    pub sort: Sort,
    pub entries: Vec<Entry>,
    /// Sichtbare Einträge in Anzeigereihenfolge.
    pub view: Vec<usize>,
    /// Zeile unter dem Cursor; Zeile 0 ist „..“, falls vorhanden.
    pub cursor: usize,
    pub anchor: usize,
    /// Nichts ausgewählt: `cursor` merkt sich nur noch die Stelle, ist nicht zu
    /// sehen und darf für keinen Befehl zählen.
    pub idle: bool,
    pub marked: HashSet<OsString>,
    pub filter: String,
    pub scroll_to_cursor: bool,
    pub scroll: f32,
    pub visible_rows: usize,
    /// Wo die Seite und ihre Liste gerade zu sehen sind, zum Ablegen mit der Maus.
    pub area: egui::Rect,
    pub list_area: egui::Rect,
    /// Wird gerade ein anderer Ordner geöffnet?
    pub navigating: Option<PathBuf>,
    /// Beim nächsten Neuladen auf diesen Namen springen.
    pub select_next: Option<OsString>,
    loading: bool,
    generation: u64,
    watch: Option<FolderWatch>,
    dirty: Arc<AtomicBool>,
    loaded_once: bool,
    started: Instant,
    next_reload: Instant,
}

impl Tab {
    pub fn new(path: PathBuf, sort: Sort) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let now = Instant::now();
        Self {
            id: NEXT.fetch_add(1, Relaxed),
            path_text: path.display().to_string(),
            path,
            archive: None,
            sort,
            entries: Vec::new(),
            view: Vec::new(),
            cursor: 0,
            anchor: 0,
            idle: false,
            marked: HashSet::new(),
            filter: String::new(),
            scroll_to_cursor: true,
            scroll: 0.0,
            visible_rows: 20,
            area: egui::Rect::NOTHING,
            list_area: egui::Rect::NOTHING,
            navigating: None,
            select_next: None,
            loading: false,
            generation: 0,
            watch: None,
            dirty: Arc::new(AtomicBool::new(false)),
            loaded_once: false,
            started: now,
            next_reload: now,
        }
    }

    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// Der Ordner auf der Festplatte; bei einem ZIP der, in dem es liegt.
    pub fn folder(&self) -> &Path {
        match &self.archive {
            Some((zip, _)) => zip.parent().unwrap_or(zip),
            None => &self.path,
        }
    }

    pub fn has_parent(&self) -> bool {
        self.path.parent().is_some()
    }

    #[cfg(test)]
    pub fn ready(&self) -> bool {
        self.loaded_once && !self.loading && !self.dirty.load(Relaxed)
    }

    fn up_rows(&self) -> usize {
        usize::from(self.has_parent())
    }

    pub fn rows(&self) -> usize {
        self.view.len() + self.up_rows()
    }

    /// Eintrag in einer Zeile; `None` bei „..“ oder außerhalb der Liste.
    pub fn entry(&self, row: usize) -> Option<&Entry> {
        let i = row.checked_sub(self.up_rows())?;
        self.view.get(i).map(|&i| &self.entries[i])
    }

    /// Ausgewählter Eintrag; `None` auch, wenn nichts ausgewählt ist.
    pub fn current(&self) -> Option<&Entry> {
        self.entry(self.cursor).filter(|_| !self.idle)
    }

    /// Hebt Markierungen und Auswahl auf.
    pub fn deselect(&mut self) {
        self.marked.clear();
        self.idle = true;
    }

    pub fn is_up_row(&self, row: usize) -> bool {
        row < self.up_rows()
    }

    /// Sichtbare markierte Einträge, sonst der unter dem Cursor. Was der
    /// Filter ausblendet, wird nie bearbeitet, auch wenn es markiert ist.
    pub fn targets(&self) -> Vec<PathBuf> {
        let marked: Vec<PathBuf> = self
            .visible()
            .filter(|e| self.marked.contains(&e.name))
            .map(|e| self.path.join(&e.name))
            .collect();
        if marked.is_empty() {
            self.current()
                .map(|e| self.path.join(&e.name))
                .into_iter()
                .collect()
        } else {
            marked
        }
    }

    pub fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.view.iter().map(|&i| &self.entries[i])
    }

    pub fn move_cursor(&mut self, row: usize) {
        self.cursor = row.min(self.rows().saturating_sub(1));
        self.anchor = self.cursor;
        self.idle = false;
        self.scroll_to_cursor = true;
    }

    pub fn toggle_mark(&mut self, row: usize) {
        if let Some(name) = self.entry(row).map(|e| e.name.clone()) {
            if !self.marked.remove(&name) {
                self.marked.insert(name);
            }
        }
    }

    /// Markiert alles zwischen Ankerzeile und `row`.
    pub fn mark_range(&mut self, row: usize) {
        let (a, b) = (self.anchor.min(row), self.anchor.max(row));
        let names: Vec<OsString> = (a..=b)
            .filter_map(|r| self.entry(r).map(|e| e.name.clone()))
            .collect();
        self.marked.extend(names);
        self.idle = false;
        self.cursor = row.min(self.rows().saturating_sub(1));
        self.scroll_to_cursor = true;
    }

    /// Alles Sichtbare markieren, oder die Markierung aufheben, wenn bereits
    /// alles markiert ist.
    pub fn mark_all(&mut self) {
        let names: Vec<OsString> = self.visible().map(|e| e.name.clone()).collect();
        if names.iter().all(|n| self.marked.contains(n)) {
            for n in &names {
                self.marked.remove(n);
            }
        } else {
            self.marked.extend(names);
        }
    }

    pub fn set_filter(&mut self, filter: String, show_hidden: bool) {
        self.filter = filter;
        self.update_view(show_hidden);
        // Beim Filtern direkt auf den ersten Treffer, nicht auf „..“.
        if !self.filter.is_empty() && self.current().is_none() && !self.view.is_empty() {
            self.move_cursor(self.up_rows());
        }
    }

    /// Baut die Ansicht neu auf; der Cursor bleibt auf demselben Eintrag.
    pub fn update_view(&mut self, show_hidden: bool) {
        let idle = self.idle;
        let name = self.entry(self.cursor).map(|e| e.name.clone());
        self.view = listing::view(&self.entries, self.sort, &self.filter, show_hidden);
        let row = name.and_then(|n| self.row_of(&n)).unwrap_or(self.cursor);
        self.move_cursor(row);
        if idle {
            self.idle = true;
            self.scroll_to_cursor = false;
        }
    }

    pub fn row_of(&self, name: &std::ffi::OsStr) -> Option<usize> {
        self.visible()
            .position(|e| e.name == name)
            .map(|i| i + self.up_rows())
    }

    /// Beendet die Überwachung, wenn der Ordner in einem der Pfade liegt.
    /// Sonst könnte Windows ihn nicht umbenennen, verschieben oder löschen.
    pub fn release_watch(&mut self, paths: &[PathBuf]) {
        if paths.iter().any(|p| self.path.starts_with(p)) {
            self.watch = None;
        }
    }

    /// Öffnet einen anderen Ordner. Der alte bleibt sichtbar, bis der neue
    /// gelesen ist oder feststeht, dass es nicht geht.
    pub fn navigate(&mut self, path: PathBuf, select: Option<OsString>, tx: &Sender<Msg>, ctx: &egui::Context) {
        self.navigating = Some(path.clone());
        self.load(path, select, true, tx, ctx);
    }

    pub fn reload(&mut self, tx: &Sender<Msg>, ctx: &egui::Context) {
        if self.navigating.is_none() {
            let select = self.select_next.take();
            self.load(self.path.clone(), select, false, tx, ctx);
        }
    }

    /// Lädt nach, wenn der Ordner sich geändert hat oder noch nie geladen wurde.
    pub fn poll(&mut self, tx: &Sender<Msg>, ctx: &egui::Context) {
        if self.loading || self.navigating.is_some() {
            return;
        }
        if !self.loaded_once {
            self.reload(tx, ctx);
        } else if self.dirty.load(Relaxed) {
            let now = Instant::now();
            if now >= self.next_reload {
                self.reload(tx, ctx);
            } else {
                ctx.request_repaint_after(self.next_reload - now);
            }
        }
    }

    fn load(
        &mut self,
        target: PathBuf,
        select: Option<OsString>,
        navigate: bool,
        tx: &Sender<Msg>,
        ctx: &egui::Context,
    ) {
        self.generation += 1;
        self.loading = true;
        self.started = Instant::now();
        self.dirty.store(false, Relaxed);
        let (tab, generation) = (self.id, self.generation);
        let need_watch = self.watch.is_none() || target != self.path;
        let dirty = self.dirty.clone();
        let (tx, ctx) = (tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let watch = |path: &Path| {
                let (dirty, ctx) = (dirty.clone(), ctx.clone());
                listing::watch(path, move || {
                    if !dirty.swap(true, Relaxed) {
                        ctx.request_repaint();
                    }
                })
            };
            let result = read(target, select, navigate, need_watch, &watch);
            let _ = tx.send(Msg::Loaded(Loaded {
                tab,
                generation,
                result,
            }));
            ctx.request_repaint();
        });
    }

    /// Übernimmt ein Ladeergebnis. Liefert eine Fehlermeldung zum Anzeigen.
    pub fn accept(&mut self, loaded: Loaded, show_hidden: bool) -> Option<(PathBuf, String)> {
        if loaded.generation != self.generation {
            return None;
        }
        self.loading = false;
        self.loaded_once = true;
        let navigated = self.navigating.take().is_some();
        // Bei sehr großen Ordnern seltener neu laden.
        let took = self.started.elapsed();
        self.next_reload = Instant::now() + (took * 5).max(Duration::from_millis(300));
        let content = match loaded.result {
            Ok(c) => c,
            Err(e) => {
                self.path_text = self.path.display().to_string();
                return Some(e);
            }
        };
        let changed = content.path != self.path;
        if content.watch.is_some() || changed {
            self.watch = content.watch;
        }
        if changed || navigated {
            self.filter.clear();
            self.marked.clear();
            self.cursor = 0;
            self.idle = false;
            self.scroll = 0.0;
        }
        let current = self.entry(self.cursor).map(|e| e.name.clone());
        self.path = content.path;
        self.archive = content.archive;
        self.path_text = self.path.display().to_string();
        self.entries = content.entries;
        let names: HashSet<&OsString> = self.entries.iter().map(|e| &e.name).collect();
        self.marked.retain(|n| names.contains(n));
        self.view = listing::view(&self.entries, self.sort, &self.filter, show_hidden);
        let wanted = content.select.as_ref().and_then(|n| self.row_of(n));
        let row = wanted.or_else(|| current.and_then(|n| self.row_of(&n)));
        self.idle &= wanted.is_none();
        let before = self.cursor;
        self.cursor = row.unwrap_or(self.cursor).min(self.rows().saturating_sub(1));
        self.anchor = self.cursor;
        // Automatisches Aktualisieren darf die Liste nicht wegscrollen.
        if changed || navigated || wanted.is_some() || self.cursor != before {
            self.scroll_to_cursor = true;
        }
        None
    }
}

fn read(
    mut path: PathBuf,
    mut select: Option<OsString>,
    navigate: bool,
    mut need_watch: bool,
    watch: &dyn Fn(&Path) -> Option<FolderWatch>,
) -> Result<Content, (PathBuf, String)> {
    let mut zip = archive::split(&path);
    if zip.is_some() {
        // Gelesen wird weiter unten.
    } else if navigate {
        // Eine eingetippte Datei: ihren Ordner öffnen und sie auswählen.
        match fs::metadata(sys::long(&path)) {
            Ok(m) if m.is_file() => {
                select = path.file_name().map(Into::into);
                path = path.parent().map_or(path.clone(), Path::to_path_buf);
            }
            Ok(_) => {}
            Err(e) => return Err((path, error::describe(&e))),
        }
    } else if !fs::metadata(sys::long(&path)).is_ok_and(|m| m.is_dir()) {
        // Der angezeigte Ordner ist weg: zum nächsten vorhandenen darüber.
        path = sys::nearest_existing(&path).unwrap_or_else(home);
        need_watch = true;
    }
    let mut inside = None;
    if let Some((file, inner)) = &zip {
        match archive::list(file, inner) {
            Ok(entries) => inside = Some(entries),
            Err(e) if navigate => return Err((path, e)),
            // Das ZIP ist kaputt oder der Ordner darin weg: daneben weitermachen.
            Err(_) => {
                path = file.parent().map_or(path.clone(), Path::to_path_buf);
                zip = None;
                need_watch = true;
            }
        }
    }
    // Erst überwachen, dann lesen, damit keine Änderung durchrutscht. Bei
    // einem ZIP zählt der Ordner, in dem es liegt.
    let watched = zip.as_ref().and_then(|(file, _)| file.parent()).unwrap_or(&path);
    let watch = need_watch.then(|| watch(watched)).flatten();
    match inside.map_or_else(|| listing::read(&path), Ok) {
        Ok(entries) => Ok(Content {
            archive: zip,
            east_asian: entries
                .iter()
                .any(|e| theme::needs_east_asian(&e.stem) || theme::needs_east_asian(&e.ext)),
            path,
            entries,
            watch,
            select,
        }),
        Err(e) => Err((path, e)),
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\"))
}

pub struct Pane {
    pub tabs: Vec<Tab>,
    pub active: usize,
}

impl Pane {
    pub fn restore(side: &settings::Side) -> Self {
        let mut tabs: Vec<Tab> = side
            .tabs
            .iter()
            .filter(|t| t.path.is_absolute())
            .map(|t| Tab::new(t.path.clone(), t.sort))
            .collect();
        if tabs.is_empty() {
            tabs.push(Tab::new(home(), Sort::default()));
        }
        Self {
            active: side.active_tab.min(tabs.len() - 1),
            tabs,
        }
    }

    pub fn state(&self) -> settings::Side {
        settings::Side {
            active_tab: self.active,
            tabs: self
                .tabs
                .iter()
                .map(|t| TabState {
                    path: t.path.clone(),
                    sort: t.sort,
                })
                .collect(),
        }
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Wechselt den Tab. Verdeckte Tabs werden nicht überwacht und deshalb
    /// beim Anzeigen neu gelesen.
    pub fn switch(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            self.tab_mut().watch = None;
            self.active = index;
            self.tab_mut().loaded_once = false;
        }
    }

    pub fn new_tab(&mut self) {
        let tab = Tab::new(self.tab().path.clone(), self.tab().sort);
        self.tabs.insert(self.active + 1, tab);
        self.switch(self.active + 1);
    }

    /// Der letzte Tab bleibt immer offen.
    pub fn close_tab(&mut self, index: usize) {
        if self.tabs.len() < 2 || index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        let next = if index < self.active || self.active == self.tabs.len() {
            self.active - 1
        } else {
            self.active
        };
        if index == self.active {
            self.tabs[next].loaded_once = false;
        }
        self.active = next;
    }
}

/// Deutet Eingaben in der Pfadzeile und im Zielfeld: Anführungszeichen,
/// `%VARIABLEN%`, `D:` und Pfade relativ zum aktuellen Ordner.
pub fn resolve(base: &Path, input: &str) -> Option<PathBuf> {
    let mut text = input.trim().trim_matches('"').to_owned();
    let mut from = 0;
    while let Some(start) = text[from..].find('%').map(|i| i + from) {
        let Some(end) = text[start + 1..].find('%').map(|i| i + start + 1) else {
            break;
        };
        match std::env::var(&text[start + 1..end]) {
            Ok(value) if end > start + 1 => {
                text.replace_range(start..=end, &value);
                from = start + value.len();
            }
            _ => from = end,
        }
    }
    if text.is_empty() {
        return None;
    }
    if text.len() == 2 && text.ends_with(':') {
        text.push('\\');
    }
    let path = sys::short(Path::new(&text));
    std::path::absolute(base.join(path)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(files: &[&str]) -> (tempfile::TempDir, Tab) {
        let dir = tempfile::tempdir().unwrap();
        for f in files {
            fs::write(dir.path().join(f), "x").unwrap();
        }
        let mut tab = Tab::new(dir.path().to_path_buf(), Sort::default());
        tab.entries = listing::read(dir.path()).unwrap();
        tab.update_view(true);
        (dir, tab)
    }

    fn targets(t: &Tab) -> Vec<String> {
        t.targets()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn up_row_is_never_a_target() {
        let (_d, t) = tab(&["a"]);
        assert!(t.is_up_row(t.cursor));
        assert!(t.targets().is_empty());
    }

    #[test]
    fn hidden_marks_are_not_targets() {
        let (_d, mut t) = tab(&["apfel", "birne", "banane"]);
        t.mark_all();
        assert_eq!(targets(&t).len(), 3);
        t.set_filter("b".into(), true);
        assert_eq!(targets(&t), ["banane", "birne"]);
        t.set_filter("zzz".into(), true);
        assert!(t.targets().is_empty());
        t.set_filter(String::new(), true);
        assert_eq!(targets(&t).len(), 3);
    }

    #[test]
    fn filter_moves_cursor_to_first_match_and_sort_keeps_it() {
        let (_d, mut t) = tab(&["a", "b", "c"]);
        t.set_filter("b".into(), true);
        assert_eq!(targets(&t), ["b"]);
        t.set_filter(String::new(), true);
        t.sort.descending = true;
        t.update_view(true);
        assert_eq!(targets(&t), ["b"]);
    }

    #[test]
    fn nothing_selected_means_no_targets() {
        let (_d, mut t) = tab(&["a", "b", "c"]);
        t.move_cursor(2);
        t.toggle_mark(1);
        t.deselect();
        assert!(t.targets().is_empty() && t.current().is_none());
        // Sortieren und Filter löschen holt die Auswahl nicht heimlich zurück.
        t.sort.descending = true;
        t.update_view(true);
        t.set_filter(String::new(), true);
        assert!(t.targets().is_empty());
        t.set_filter("b".into(), true);
        assert_eq!(targets(&t), ["b"]);
    }

    #[test]
    fn range_marking() {
        let (_d, mut t) = tab(&["a", "b", "c", "d"]);
        t.move_cursor(2);
        t.mark_range(3);
        assert_eq!(targets(&t), ["b", "c"]);
    }

    #[test]
    fn closing_tabs_keeps_a_valid_active_tab() {
        let make = || Pane {
            tabs: ["a", "b", "c"]
                .map(|n| Tab::new(PathBuf::from(format!(r"X:\{n}")), Sort::default()))
                .into(),
            active: 1,
        };
        for (close, expected) in [(0, r"X:\b"), (1, r"X:\c"), (2, r"X:\b")] {
            let mut p = make();
            p.close_tab(close);
            assert_eq!(p.tab().path, Path::new(expected));
        }
        let mut p = make();
        for _ in 0..5 {
            p.close_tab(p.active);
        }
        assert_eq!(p.tabs.len(), 1);
    }

    #[test]
    fn resolves_input() {
        let base = Path::new(r"C:\a\b");
        let r = |s: &str| resolve(base, s).unwrap();
        assert_eq!(r(r"..\x"), Path::new(r"C:\a\x"));
        assert_eq!(r("\"D:\\y z\""), Path::new(r"D:\y z"));
        assert_eq!(r("d:"), Path::new(r"d:\"));
        assert_eq!(r(r"%SystemDrive%\q"), Path::new(r"C:\q"));
        assert_eq!(r("100%"), Path::new(r"C:\a\b\100%"));
        assert!(resolve(base, "  ").is_none());
    }
}
