//! Alle Dialogfenster. Jeder Dialog meldet nur zurück, was zu tun ist.

use crate::theme::Palette;
use crate::tools;
use duo_core::archive::Extract;
use duo_core::error::Problem;
use duo_core::sync::Row;
use duo_core::transfer::{Answer, Choice, Conflict, Kind, Side};
use duo_core::viewer::Document;
use duo_core::{format, names};
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, vec2, Button, Color32, FontId, Id, Key, Modal, RichText, ScrollArea, TextEdit, Ui,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub enum Dialog {
    Message { title: String, text: String },
    Problems { title: String, intro: String, list: Vec<Problem> },
    /// `archive` ist gesetzt, wenn aus einem ZIP entpackt wird.
    Transfer { kind: Kind, sources: Vec<PathBuf>, base: PathBuf, dest: String, archive: Option<Extract> },
    Zip { sources: Vec<PathBuf>, base: PathBuf, target: String },
    MultiRename(Box<tools::MultiRename>),
    Search(Box<tools::Search>),
    Sync(Box<tools::Sync>),
    Network(Box<tools::Network>),
    NewFolder { parent: PathBuf, name: String },
    Rename { path: PathBuf, is_dir: bool, name: String },
    Recycle { paths: Vec<PathBuf> },
    DeleteForever { paths: Vec<PathBuf> },
    /// Der Papierkorb hat diese Einträge nicht angenommen.
    NotRecyclable { list: Vec<Problem> },
    Favorites { cursor: usize },
    Settings { editor: String },
    Help,
    Viewer(Viewer),
    Quit,
}

pub struct Viewer {
    pub path: PathBuf,
    pub doc: Option<Result<Document, String>>,
    pub hex: bool,
    pub offset: f32,
}

/// Was die Oberfläche nach dem Dialog tun soll.
pub enum Act {
    Keep,
    Close,
    Transfer { kind: Kind, sources: Vec<PathBuf>, dest: String, base: PathBuf, archive: Option<Extract> },
    Zip { sources: Vec<PathBuf>, base: PathBuf, target: String },
    RenameMany(Vec<(PathBuf, String)>),
    Sync(Vec<Row>),
    /// Netzwerkordner öffnen, bei Bedarf mit Anmeldung.
    Connect(PathBuf),
    /// Ordner öffnen und einen Eintrag darin auswählen.
    GoTo(PathBuf, OsString),
    NewFolder(PathBuf, String),
    Rename(PathBuf, String),
    Recycle(Vec<PathBuf>),
    DeleteForever(Vec<PathBuf>),
    OpenFavorite(PathBuf),
    SaveSettings { editor: String },
    Quit,
}

pub struct Shared<'a> {
    pub pal: &'a Palette,
    /// Erstes Bild dieses Dialogs: Fokus setzen.
    pub fresh: bool,
    pub favorites: &'a mut Vec<PathBuf>,
    pub current: &'a Path,
    pub dark: &'a mut bool,
    pub show_hidden: &'a mut bool,
    pub settings_file: &'a str,
}

pub(crate) fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(18.0).strong());
    ui.add_space(6.0);
}

/// Hauptschaltfläche; bekommt auf Wunsch den Fokus, damit Enter sie auslöst.
pub(crate) fn main_button(ui: &mut Ui, text: &str, color: Color32, on: Color32, enabled: bool, focus: bool) -> bool {
    let r = ui.add_enabled(
        enabled,
        Button::new(RichText::new(text).color(on).strong()).fill(color),
    );
    if focus {
        r.request_focus();
    }
    r.clicked()
}

fn path_lines(ui: &mut Ui, paths: &[PathBuf], pal: &Palette) {
    const MAX: usize = 6;
    for p in paths.iter().take(MAX) {
        let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
        ui.add(egui::Label::new(RichText::new(name).color(pal.dim)).truncate());
    }
    if paths.len() > MAX {
        ui.label(RichText::new(format!("und {} weitere", format::number((paths.len() - MAX) as u64))).color(pal.dim));
    }
}

pub fn count(n: usize) -> String {
    match n {
        1 => "1 Eintrag".into(),
        n => format!("{} Einträge", format::number(n as u64)),
    }
}

fn select_text(ctx: &egui::Context, id: Id, chars: usize) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(chars))));
    state.store(ctx, id);
}

/// Eingabefeld mit Fokus; `true`, wenn Enter gedrückt wurde.
fn input(ui: &mut Ui, text: &mut String, fresh: bool, select: Option<usize>) -> bool {
    let id = Id::unique("dialog-eingabe");
    let r = ui.add(
        TextEdit::singleline(text)
            .id(id)
            .margin(vec2(8.0, 6.0))
            .desired_width(f32::INFINITY),
    );
    if fresh {
        r.request_focus();
        // Erst nach dem Zeichnen: Das Feld legt dabei seinen eigenen Zustand an.
        let all = text.chars().count();
        select_text(ui.ctx(), id, select.unwrap_or(all));
    }
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if enter {
        // Bei ungültiger Eingabe bleibt der Dialog offen, dann weitertippen.
        r.request_focus();
    }
    enter
}

pub fn show(ctx: &egui::Context, dialog: &mut Dialog, s: &mut Shared) -> Act {
    let pal = s.pal;
    match dialog {
        Dialog::Viewer(v) => return viewer(ctx, v, pal),
        Dialog::MultiRename(m) => return tools::multi_rename(ctx, m, s.fresh, pal),
        Dialog::Search(q) => return tools::search(ctx, q, s.fresh, pal),
        Dialog::Sync(y) => return tools::sync(ctx, y, s.fresh, pal),
        Dialog::Network(n) => return tools::network(ctx, n, s.fresh, pal),
        _ => {}
    }
    let width = match dialog {
        Dialog::Problems { .. } | Dialog::NotRecyclable { .. } | Dialog::Help => 600.0,
        _ => 480.0,
    };
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(18);
    let response = Modal::new(Id::unique("dialog")).frame(frame).show(ctx, |ui| {
        ui.set_width(width);
        body(ui, dialog, s)
    });
    match response.inner {
        // Klick daneben schließt nicht: Eingaben gingen sonst verloren.
        Act::Keep if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) => Act::Close,
        act => act,
    }
}

fn body(ui: &mut Ui, dialog: &mut Dialog, s: &mut Shared) -> Act {
    let pal = s.pal;
    let fresh = s.fresh;
    let mut act = Act::Keep;
    match dialog {
        Dialog::Message { title, text } => {
            heading(ui, title);
            ui.label(text.as_str());
            ui.add_space(10.0);
            if main_button(ui, "OK", pal.accent, pal.on_accent, true, fresh) {
                act = Act::Close;
            }
        }
        Dialog::Problems { title, intro, list } => {
            heading(ui, title);
            ui.label(intro.as_str());
            problem_list(ui, list, pal);
            if main_button(ui, "OK", pal.accent, pal.on_accent, true, fresh) {
                act = Act::Close;
            }
        }
        Dialog::Transfer { kind, sources, base, dest, archive } => {
            let (verb, label) = match (&archive, *kind) {
                (Some(_), _) => ("entpacken", "Entpacken"),
                (None, Kind::Copy) => ("kopieren", "Kopieren"),
                (None, Kind::Move) => ("verschieben", "Verschieben"),
            };
            heading(ui, &format!("{} {verb}", count(sources.len())));
            path_lines(ui, sources, pal);
            ui.add_space(6.0);
            ui.label("Zielordner:");
            let enter = input(ui, dest, fresh, None);
            ui.label(RichText::new("Fehlt der Zielordner, wird er angelegt.").small().color(pal.dim));
            ui.add_space(8.0);
            let ready = !dest.trim().is_empty();
            ui.horizontal(|ui| {
                if main_button(ui, label, pal.accent, pal.on_accent, ready, false) || (enter && ready) {
                    act = Act::Transfer {
                        kind: *kind,
                        sources: std::mem::take(sources),
                        dest: std::mem::take(dest),
                        base: base.clone(),
                        archive: archive.take(),
                    };
                }
                if ui.button("Abbrechen").clicked() {
                    act = Act::Close;
                }
            });
        }
        Dialog::Zip { sources, base, target } => {
            heading(ui, &format!("{} in ein ZIP packen", count(sources.len())));
            path_lines(ui, sources, pal);
            ui.add_space(6.0);
            ui.label("Neue ZIP-Datei:");
            let enter = input(ui, target, fresh, None);
            ui.label(RichText::new("Eine vorhandene Datei wird nicht überschrieben.").small().color(pal.dim));
            ui.add_space(8.0);
            let ready = !target.trim().is_empty();
            ui.horizontal(|ui| {
                if main_button(ui, "ZIP erstellen", pal.accent, pal.on_accent, ready, false) || (enter && ready) {
                    act = Act::Zip {
                        sources: std::mem::take(sources),
                        base: base.clone(),
                        target: std::mem::take(target),
                    };
                }
                if ui.button("Abbrechen").clicked() {
                    act = Act::Close;
                }
            });
        }        Dialog::NewFolder { parent, name } => {
            heading(ui, "Neuer Ordner");
            let (ok, enter) = name_input(ui, name, fresh, None, pal);
            ui.horizontal(|ui| {
                if main_button(ui, "Anlegen", pal.accent, pal.on_accent, ok, false) || (enter && ok) {
                    act = Act::NewFolder(parent.clone(), name.clone());
                }
                if ui.button("Abbrechen").clicked() {
                    act = Act::Close;
                }
            });
        }
        Dialog::Rename { path, is_dir, name } => {
            heading(ui, "Umbenennen");
            // Bei Dateien nur den Namen ohne Endung vorauswählen.
            let stem = match name.rfind('.') {
                Some(i) if i > 0 && !*is_dir => name[..i].chars().count(),
                _ => name.chars().count(),
            };
            let (ok, enter) = name_input(ui, name, fresh, Some(stem), pal);
            ui.horizontal(|ui| {
                if main_button(ui, "Umbenennen", pal.accent, pal.on_accent, ok, false) || (enter && ok) {
                    act = Act::Rename(path.clone(), name.clone());
                }
                if ui.button("Abbrechen").clicked() {
                    act = Act::Close;
                }
            });
        }
        Dialog::Recycle { paths } => {
            heading(ui, &format!("{} in den Papierkorb legen?", count(paths.len())));
            path_lines(ui, paths, pal);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if main_button(ui, "In den Papierkorb", pal.accent, pal.on_accent, true, fresh) {
                    act = Act::Recycle(std::mem::take(paths));
                }
                if ui.button("Abbrechen").clicked() {
                    act = Act::Close;
                }
            });
        }
        Dialog::DeleteForever { paths } => {
            heading(ui, &format!("{} endgültig löschen?", count(paths.len())));
            path_lines(ui, paths, pal);
            ui.add_space(6.0);
            ui.label(
                RichText::new("Das lässt sich nicht rückgängig machen. Ordner werden mit ihrem ganzen Inhalt gelöscht.")
                    .color(pal.danger),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let cancel = ui.button("Abbrechen");
                if fresh {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    act = Act::Close;
                }
                if main_button(ui, "Endgültig löschen", pal.danger, Color32::WHITE, true, false) {
                    act = Act::DeleteForever(std::mem::take(paths));
                }
            });
        }
        Dialog::NotRecyclable { list } => {
            heading(ui, "Papierkorb nicht möglich");
            ui.label(format!(
                "{} passt nicht in den Papierkorb und wurde nicht gelöscht:",
                count(list.len())
            ));
            problem_list(ui, list, pal);
            ui.label(RichText::new("Stattdessen endgültig löschen? Das lässt sich nicht rückgängig machen.").color(pal.danger));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let keep = ui.button("Behalten");
                if fresh {
                    keep.request_focus();
                }
                if keep.clicked() {
                    act = Act::Close;
                }
                if main_button(ui, "Endgültig löschen", pal.danger, Color32::WHITE, true, false) {
                    act = Act::DeleteForever(list.iter().map(|p| p.path.clone()).collect());
                }
            });
        }
        Dialog::Favorites { cursor } => act = favorites(ui, cursor, s),
        Dialog::Settings { editor } => {
            heading(ui, "Einstellungen");
            ui.checkbox(s.dark, "Dunkles Design");
            ui.checkbox(s.show_hidden, "Versteckte Dateien und Ordner zeigen");
            ui.add_space(8.0);
            ui.label("Editor für F4:");
            let enter = input(ui, editor, fresh, None);
            ui.label(
                RichText::new(r"Programmname oder voller Pfad, z. B. C:\Programme\Notepad++\notepad++.exe")
                    .small()
                    .color(pal.dim),
            );
            ui.add_space(8.0);
            ui.label(RichText::new(format!("Gespeichert in {}", s.settings_file)).small().color(pal.dim));
            ui.add_space(8.0);
            if main_button(ui, "Fertig", pal.accent, pal.on_accent, true, false) || enter {
                act = Act::SaveSettings { editor: editor.clone() };
            }
        }
        Dialog::Help => {
            heading(ui, "Tasten");
            egui::Grid::new("hilfe").num_columns(4).spacing([14.0, 5.0]).show(ui, |ui| {
                for pair in HELP.chunks(2) {
                    for (key, what) in pair {
                        ui.label(RichText::new(*key).strong().color(pal.accent));
                        ui.label(*what);
                    }
                    ui.end_row();
                }
            });
            ui.add_space(10.0);
            if main_button(ui, "Schließen", pal.accent, pal.on_accent, true, fresh) {
                act = Act::Close;
            }
        }
        Dialog::Quit => {
            heading(ui, "Es läuft noch ein Vorgang");
            ui.label("Beim Beenden wird er abgebrochen. Fertige Dateien bleiben erhalten, halbe Kopien werden entfernt.");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if main_button(ui, "Weiterlaufen lassen", pal.accent, pal.on_accent, true, fresh) {
                    act = Act::Close;
                }
                if ui.button("Abbrechen und beenden").clicked() {
                    act = Act::Quit;
                }
            });
        }
        Dialog::Viewer(_) | Dialog::MultiRename(_) | Dialog::Search(_) | Dialog::Sync(_) | Dialog::Network(_) => {}
    }
    act
}

const HELP: &[(&str, &str)] = &[
    ("F1", "Diese Hilfe"),
    ("F2", "Umbenennen"),
    ("F3", "Ansehen"),
    ("F4", "Bearbeiten"),
    ("F5", "Kopieren"),
    ("F6", "Verschieben"),
    ("F7", "Neuer Ordner"),
    ("F8, Entf", "In den Papierkorb"),
    ("Umschalt+Entf", "Endgültig löschen"),
    ("Enter", "Öffnen"),
    ("Tab", "Seite wechseln"),
    ("Rücktaste", "Ordner hoch"),
    ("Einfg", "Markieren und weiter"),
    ("Leertaste", "Markieren"),
    ("Umschalt+Pfeile", "Bereich markieren"),
    ("Strg+A", "Alles markieren"),
    ("Buchstaben", "Liste filtern"),
    ("Esc", "Filter, dann Markierung löschen"),
    ("Strg+T", "Neuer Tab"),
    ("Strg+W", "Tab schließen"),
    ("Strg+Tab", "Nächster Tab"),
    ("Strg+D", "Favoriten"),
    ("Strg+L", "Zur Pfadzeile"),
    ("Strg+R", "Neu laden"),
    ("Strg+H", "Versteckte zeigen"),
    ("* und ?", "Platzhalter im Filter"),
    ("Rechtsklick", "Menü"),
    ("F2 mit Markierung", "Mehrere umbenennen"),
    ("Strg+M", "Mehrere umbenennen"),
    ("Alt+F7", "Dateien suchen"),
    ("Strg+S", "Ordner abgleichen"),
    ("Alt+F5", "ZIP erstellen"),
    ("Alt+F9", "ZIP entpacken"),
    ("Strg+Q", "Vorschau"),
    ("Strg+N", "Netzwerk"),
    ("Strg+Klick", "Markieren"),
    ("Mit Maus ziehen", "Auf andere Seite"),
    ("Strg beim Ziehen", "Kopieren"),
];

fn problem_list(ui: &mut Ui, list: &[Problem], pal: &Palette) {
    ui.add_space(6.0);
    ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
        for p in list.iter().take(500) {
            if !p.path.as_os_str().is_empty() {
                ui.add(egui::Label::new(RichText::new(p.path.display().to_string()).strong()).wrap());
            }
            ui.add(egui::Label::new(RichText::new(&p.message).color(pal.dim)).wrap());
            ui.add_space(4.0);
        }
        if list.len() > 500 {
            ui.label(format!("und {} weitere", format::number((list.len() - 500) as u64)));
        }
    });
    ui.add_space(8.0);
}

fn name_input(ui: &mut Ui, name: &mut String, fresh: bool, select: Option<usize>, pal: &Palette) -> (bool, bool) {
    let enter = input(ui, name, fresh, select);
    let check = names::validate(name);
    let hint = match &check {
        Err(e) if !name.is_empty() => e.as_str(),
        _ => " ",
    };
    ui.label(RichText::new(hint).color(pal.danger));
    ui.add_space(4.0);
    (check.is_ok(), enter)
}

fn favorites(ui: &mut Ui, cursor: &mut usize, s: &mut Shared) -> Act {
    let pal = s.pal;
    let mut act = Act::Keep;
    heading(ui, "Favoriten");
    let (up, down, enter, delete) = ui.input_mut(|i| {
        let mut key = |k| i.consume_key(egui::Modifiers::NONE, k);
        (key(Key::ArrowUp), key(Key::ArrowDown), key(Key::Enter), key(Key::Delete))
    });
    if up {
        *cursor = cursor.saturating_sub(1);
    }
    if down {
        *cursor += 1;
    }
    let mut remove = delete.then_some(*cursor);
    if s.favorites.is_empty() {
        ui.label(RichText::new("Noch keine Favoriten.").color(pal.dim));
    }
    ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        for (i, path) in s.favorites.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.button("×").on_hover_text("Aus den Favoriten entfernen (Entf)").clicked() {
                    remove = Some(i);
                }
                let text = RichText::new(path.display().to_string());
                let r = ui.add(
                    Button::selectable(i == *cursor, text)
                        .truncate()
                        .min_size(vec2(ui.available_width(), 0.0)),
                );
                if i == *cursor && (up || down) {
                    r.scroll_to_me(None);
                }
                if r.clicked() {
                    act = Act::OpenFavorite(path.clone());
                }
            });
        }
    });
    if enter {
        if let Some(p) = s.favorites.get(*cursor) {
            act = Act::OpenFavorite(p.clone());
        }
    }
    if let Some(i) = remove.filter(|i| *i < s.favorites.len()) {
        s.favorites.remove(i);
    }
    *cursor = (*cursor).min(s.favorites.len().saturating_sub(1));
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let known = s.favorites.iter().any(|p| p == s.current);
        let add = ui.add_enabled(!known, Button::new("Aktuellen Ordner hinzufügen"));
        let plus = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "+")));
        if add.on_hover_text("Taste +").clicked() || (plus && !known) {
            s.favorites.push(s.current.to_path_buf());
            *cursor = s.favorites.len() - 1;
        }
        if ui.button("Schließen").clicked() {
            act = Act::Close;
        }
    });
    ui.add(egui::Label::new(RichText::new(s.current.display().to_string()).small().color(pal.dim)).truncate());
    act
}

fn viewer(ctx: &egui::Context, v: &mut Viewer, pal: &Palette) -> Act {
    let mut act = Act::Keep;
    let size = ctx.content_rect().size() * 0.92;
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(14);
    Modal::new(Id::unique("betrachter")).frame(frame).show(ctx, |ui| {
        ui.set_width(size.x - 30.0);
        ui.set_height(size.y - 30.0);
        ui.horizontal(|ui| {
            if ui.button("Schließen").clicked() {
                act = Act::Close;
            }
            if let Some(Ok(doc)) = &v.doc {
                let before = v.hex;
                ui.selectable_value(&mut v.hex, false, "Text");
                ui.selectable_value(&mut v.hex, true, "Hex");
                if before != v.hex {
                    v.offset = 0.0;
                }
                let mut info = format!("{}  ·  {}", format::size(doc.size), doc.encoding);
                if doc.truncated() {
                    info += &format!("  ·  nur die ersten {} geladen", format::size(doc.bytes.len() as u64));
                }
                ui.label(RichText::new(info).color(pal.dim));
            }
            ui.add(egui::Label::new(RichText::new(v.path.display().to_string()).strong()).truncate());
        });
        ui.separator();
        match &v.doc {
            None => {
                ui.label("Wird geladen …");
            }
            Some(Err(e)) => {
                ui.colored_label(pal.danger, e);
            }
            Some(Ok(doc)) => {
                document(ui, doc, v.hex, &mut v.offset, true, pal);
            }
        }
    });
    let close = ctx.input_mut(|i| {
        i.consume_key(egui::Modifiers::NONE, Key::Escape) || i.consume_key(egui::Modifiers::NONE, Key::F3)
    });
    if close {
        Act::Close
    } else {
        act
    }
}

/// Zeichnet Text oder Hex mit Rollbalken. `keys`: Pfeiltasten blättern.
pub(crate) fn document(ui: &mut Ui, doc: &Document, hex: bool, offset: &mut f32, keys: bool, pal: &Palette) {
    const LINE: f32 = 17.0;
    let rows = if hex { doc.hex_rows() } else { doc.lines.len() };
    if rows == 0 {
        ui.label(RichText::new("Die Datei ist leer.").color(pal.dim));
        return;
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let page = (ui.available_height() - LINE * 2.0).max(LINE);
    let step = ui.input(|i| {
        [
            (Key::ArrowDown, LINE),
            (Key::ArrowUp, -LINE),
            (Key::PageDown, page),
            (Key::PageUp, -page),
            (Key::Home, f32::NEG_INFINITY),
            (Key::End, rows as f32 * LINE),
        ]
        .iter()
        .filter(|(k, _)| i.key_pressed(*k))
        .map(|(_, d)| *d)
        .sum::<f32>()
    });
    let mut area = ScrollArea::both().id_salt(hex).auto_shrink(false);
    if keys && step != 0.0 {
        let max = (rows as f32 * LINE - page).max(0.0);
        area = area.vertical_scroll_offset((*offset + step).clamp(0.0, max));
    }
    let out = area.show_rows(ui, LINE, rows, |ui, range| {
        for row in range {
            let text = if hex { doc.hex_row(row) } else { doc.lines[row].clone() };
            let galley = ui.painter().layout_no_wrap(text, FontId::monospace(13.0), pal.text);
            let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x, LINE), egui::Sense::hover());
            ui.painter().galley(rect.min, galley, pal.text);
        }
    });
    *offset = out.state.clamped_offset().y;
}

/// `Some(None)` bricht den ganzen Vorgang ab.
pub fn conflict(ctx: &egui::Context, c: &Conflict, for_all: &mut bool, fresh: bool, pal: &Palette) -> Option<Option<Answer>> {
    let mut result = None;
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(18);
    Modal::new(Id::unique("konflikt")).frame(frame).show(ctx, |ui| {
        ui.set_width(560.0);
        heading(ui, "Am Ziel gibt es diesen Namen schon");
        let name = c.target.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        ui.add(egui::Label::new(RichText::new(name).size(15.0).color(pal.accent)).wrap());
        ui.add_space(6.0);
        side(ui, "Neu", &c.source, &c.target, pal);
        side(ui, "Vorhanden", &c.target, &c.source, pal);
        ui.add_space(8.0);
        if c.type_clash {
            ui.label("Ein Ordner oder Link trifft auf einen anderen Typ. Überschreiben ist deshalb nicht möglich.");
            ui.add_space(4.0);
        }
        ui.checkbox(for_all, "Für alle weiteren Konflikte dieser Art übernehmen");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            // Der Fokus liegt auf der harmlosen Wahl.
            let skip = ui.button("Überspringen");
            if fresh {
                skip.request_focus();
            }
            let mut pick = |choice| result = Some(Some(Answer { choice, for_all: *for_all }));
            if skip.clicked() {
                pick(Choice::Skip);
            }
            if ui.button("Beide behalten").clicked() {
                pick(Choice::KeepBoth);
            }
            if !c.type_clash {
                if ui.button("Nur wenn neuer").clicked() {
                    pick(Choice::NewerOnly);
                }
                if main_button(ui, "Überschreiben", pal.accent, pal.on_accent, true, false) {
                    pick(Choice::Overwrite);
                }
            }
            if ui.button("Abbrechen").clicked() {
                result = Some(None);
            }
        });
    });
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        result = Some(None);
    }
    result
}

fn side(ui: &mut Ui, label: &str, me: &Side, other: &Side, pal: &Palette) {
    let mut text = if me.is_dir {
        "Ordner".to_owned()
    } else {
        format::size(me.size)
    };
    if let Some(t) = me.modified {
        text += &format!("  ·  {}", format::date(t));
        if other.modified.is_some_and(|o| t > o) {
            text += "  (neuer)";
        }
    }
    ui.horizontal(|ui| {
        ui.add_sized([80.0, 18.0], egui::Label::new(RichText::new(label).strong()));
        ui.label(text);
    });
    let folder = me.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add_space(86.0);
        ui.add(egui::Label::new(RichText::new(folder).small().color(pal.dim)).truncate());
    });
}
