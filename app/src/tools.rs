//! Die großen Werkzeugfenster: Mehrfach-Umbenennen, Suche und Abgleich.

use crate::dialogs::{count, heading, main_button, Act};
use crate::pane::resolve;
use crate::pane_view::cell;
use crate::theme::Palette;
use duo_core::batch::{self, Case, Rules};
use duo_core::format;
use duo_core::network::{self, Refused, Server};
use duo_core::search::{self, Hit, Query, Summary};
use duo_core::sync::{self, Action, Direction, Info, Relation, Row};
use duo_core::transfer::Control;
use eframe::egui::{
    self, pos2, vec2, Button, DragValue, Id, Key, Label, Modal, Modifiers, Rect, RichText, ScrollArea, Sense,
    TextEdit, Ui,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

const ROW: f32 = 22.0;

/// Fenster mit fester Größe; Esc schließt.
fn window(ctx: &egui::Context, id: &str, content: impl FnOnce(&mut Ui) -> Act) -> Act {
    let screen = ctx.content_rect().size();
    let size = vec2((screen.x - 50.0).min(1040.0), (screen.y - 50.0).min(720.0));
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(16);
    let act = Modal::new(Id::unique(id))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(size.x - 34.0);
            ui.set_height(size.y - 34.0);
            content(ui)
        })
        .inner;
    match act {
        Act::Keep if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) => Act::Close,
        act => act,
    }
}

/// Eingabefeld; `true`, wenn Enter gedrückt wurde.
fn field(ui: &mut Ui, id: &str, text: &mut String, width: f32, focus: bool) -> bool {
    let r = ui.add(
        TextEdit::singleline(text)
            .id(Id::unique(id))
            .margin(vec2(8.0, 5.0))
            .desired_width(width - 16.0),
    );
    if focus {
        r.request_focus();
    }
    r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// Beschriftung mit fester Breite, damit die Felder untereinander stehen.
fn caption(ui: &mut Ui, text: &str) {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(vec2(90.0, 24.0), layout, |ui| {
        ui.set_min_width(90.0);
        ui.label(text);
    });
}

/// Zeichnet nur die sichtbaren Zeilen und lässt unten `below` Platz.
fn table(ui: &mut Ui, id: &str, rows: usize, below: f32, pal: &Palette, reveal: Option<usize>, mut row: impl FnMut(&mut Ui, usize)) {
    let height = (ui.available_height() - below).max(ROW * 3.0);
    egui::Frame::new()
        .fill(pal.bg)
        .stroke(egui::Stroke::new(1.0, pal.line))
        .corner_radius(5)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.set_height(height - 8.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = ScrollArea::vertical().id_salt(id).auto_shrink(false);
            if let Some(i) = reveal {
                let view = ui.available_height();
                area = area.vertical_scroll_offset((i as f32 * ROW - view / 2.0).max(0.0));
            }
            area.show_rows(ui, ROW, rows, |ui, range| {
                for i in range {
                    row(ui, i);
                }
            });
        });
}

/// Teilt eine Zeile nach Anteilen in Spalten.
fn split(rect: Rect, parts: &[f32]) -> Vec<Rect> {
    let sum: f32 = parts.iter().sum();
    let mut x = rect.min.x + 6.0;
    let width = rect.width() - 12.0;
    parts
        .iter()
        .map(|p| {
            let w = width * p / sum;
            let r = Rect::from_min_max(pos2(x, rect.min.y), pos2(x + w - 10.0, rect.max.y));
            x += w;
            r
        })
        .collect()
}

// ---- Mehrfach-Umbenennen ----

pub struct MultiRename {
    dir: PathBuf,
    items: Vec<batch::Item>,
    others: Vec<String>,
    pub rules: Rules,
    /// Regeln, zu denen `rows` gehört.
    seen: Option<Rules>,
    pub rows: Result<Vec<batch::Row>, String>,
}

impl MultiRename {
    pub fn new(dir: PathBuf, items: Vec<batch::Item>, others: Vec<String>) -> Self {
        Self {
            dir,
            items,
            others,
            rules: Rules::default(),
            seen: None,
            rows: Ok(Vec::new()),
        }
    }
}

pub fn multi_rename(ctx: &egui::Context, s: &mut MultiRename, fresh: bool, pal: &Palette) -> Act {
    window(ctx, "mehrfach-umbenennen", |ui| {
        let mut act = Act::Keep;
        heading(ui, &format!("{} umbenennen", count(s.items.len())));
        let r = &mut s.rules;
        let half = (ui.available_width() - 260.0) / 2.0;
        let mut enter = false;
        ui.horizontal(|ui| {
            caption(ui, "Suchen");
            enter |= field(ui, "umbenennen-suchen", &mut r.search, half, fresh);
            ui.label("Ersetzen durch");
            enter |= field(ui, "umbenennen-ersetzen", &mut r.replace, half, false);
        });
        ui.horizontal(|ui| {
            ui.add_space(96.0);
            ui.checkbox(&mut r.regex, "Regulärer Ausdruck")
                .on_hover_text("Gruppen aus Klammern setzt du mit ${1}, ${2} … ein");
            ui.checkbox(&mut r.match_case, "Groß/klein beachten");
            ui.checkbox(&mut r.with_extension, "Endung mitbearbeiten");
        });
        ui.horizontal(|ui| {
            caption(ui, "Neuer Name");
            enter |= field(ui, "umbenennen-vorlage", &mut r.template, half + 60.0, false);
            for (label, code) in [("+ Name", "{name}"), ("+ Zähler", "{nr}"), ("+ Datum", "{datum}"), ("+ Uhrzeit", "{zeit}")] {
                if ui.button(label).on_hover_text(format!("Fügt {code} an")).clicked() {
                    r.template.push_str(code);
                }
            }
        });
        ui.horizontal(|ui| {
            caption(ui, "Zähler");
            ui.label("ab");
            ui.add(DragValue::new(&mut r.start));
            ui.label("Schritt");
            ui.add(DragValue::new(&mut r.step).range(1..=10_000));
            ui.label("Stellen");
            ui.add(DragValue::new(&mut r.digits).range(1..=9));
            ui.add_space(16.0);
            ui.label("Schreibweise");
            for (case, label) in [
                (Case::Keep, "wie bisher"),
                (Case::Lower, "klein"),
                (Case::Upper, "GROSS"),
                (Case::Words, "Wörter Groß"),
            ] {
                ui.selectable_value(&mut r.case, case, label);
            }
        });
        if s.seen.as_ref() != Some(&s.rules) {
            s.rows = batch::plan(&s.items, &s.others, &s.rules);
            s.seen = Some(s.rules.clone());
        }
        ui.add_space(6.0);

        let rows: &[batch::Row] = s.rows.as_deref().unwrap_or_default();
        let items = &s.items;
        table(ui, "umbenennen-liste", rows.len(), 46.0, pal, None, |ui, i| {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            let c = split(rect, &[4.0, 4.0, 3.0]);
            let (old, row) = (&items[i].name, &rows[i]);
            cell(ui.painter(), c[0], old, pal.dim, false);
            let color = if row.error.is_some() {
                pal.danger
            } else if row.new == *old {
                pal.dim
            } else {
                pal.text
            };
            cell(ui.painter(), c[1], &row.new, color, false);
            match &row.error {
                Some(e) => cell(ui.painter(), c[2], e, pal.danger, false),
                None if row.new == *old => cell(ui.painter(), c[2], "bleibt gleich", pal.dim, false),
                None => {}
            }
        });

        let changes = rows.iter().zip(items).filter(|(r, i)| r.new != i.name).count();
        let errors = rows.iter().filter(|r| r.error.is_some()).count();
        let ready = s.rows.is_ok() && errors == 0 && changes > 0;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if main_button(ui, "Umbenennen", pal.accent, pal.on_accent, ready, false) || (enter && ready) {
                let jobs = rows.iter().zip(items).filter(|(r, i)| r.new != i.name);
                act = Act::RenameMany(jobs.map(|(r, i)| (s.dir.join(&i.name), r.new.clone())).collect());
            }
            if ui.button("Abbrechen").clicked() {
                act = Act::Close;
            }
            match &s.rows {
                Err(e) => ui.colored_label(pal.danger, e),
                Ok(_) if errors > 0 => ui.colored_label(
                    pal.danger,
                    format!("{} mit Fehler. Erst wenn alle Namen gültig sind, geht es weiter.", count(errors)),
                ),
                Ok(_) => ui.label(RichText::new(format!("{} mit neuem Namen", count(changes))).color(pal.dim)),
            };
        });
        act
    })
}

// ---- Suche ----

enum Found {
    Hit(Hit),
    Done(Result<Summary, String>),
}

#[derive(Default)]
pub struct Search {
    pub query: Query,
    /// Eingabefeld für den Ordner, in dem gesucht wird.
    root: String,
    /// Gerade geöffneter Ordner.
    here: PathBuf,
    running: Option<(Arc<Control>, Receiver<Found>)>,
    pub hits: Vec<Hit>,
    pub result: Option<Result<Summary, String>>,
    cursor: usize,
}

impl Search {
    /// Nach einem Sprung zu einem Treffer bleibt die alte Liste stehen,
    /// sonst beginnt die Suche im geöffneten Ordner neu.
    pub fn open_at(&mut self, here: &Path) {
        self.here = here.to_path_buf();
        if self.hits.is_empty() || !here.starts_with(&self.query.root) {
            self.hits.clear();
            self.result = None;
            self.root = here.display().to_string();
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(root) = resolve(&self.here, &self.root) else { return };
        self.query.root = root;
        self.stop();
        self.hits.clear();
        self.result = None;
        self.cursor = 0;
        let ctl = Arc::new(Control::default());
        let (tx, rx) = channel();
        self.running = Some((ctl.clone(), rx));
        let (query, ctx) = (self.query.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = search::run(&query, &ctl, &mut |hit| {
                let _ = tx.send(Found::Hit(hit));
            });
            let _ = tx.send(Found::Done(result));
            ctx.request_repaint();
        });
    }

    /// Bricht eine laufende Suche ab; die bisherigen Treffer bleiben.
    pub fn stop(&mut self) {
        if let Some((ctl, _)) = &self.running {
            ctl.cancel();
        }
    }

    fn receive(&mut self) {
        let Some((_, rx)) = &self.running else { return };
        loop {
            match rx.try_recv() {
                Ok(Found::Hit(hit)) => self.hits.push(hit),
                Ok(Found::Done(result)) => {
                    self.result = Some(result);
                    self.running = None;
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Err("Interner Fehler. Die Suche wurde angehalten.".into()));
                    self.running = None;
                    return;
                }
            }
        }
    }
}

pub fn search(ctx: &egui::Context, s: &mut Search, fresh: bool, pal: &Palette) -> Act {
    s.receive();
    let running = s.running.is_some();
    if running {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    window(ctx, "suche", |ui| {
        let mut act = Act::Keep;
        heading(ui, "Dateien suchen");
        let width = ui.available_width() - 100.0;
        let mut enter = false;
        ui.horizontal(|ui| {
            caption(ui, "Name");
            enter |= field(ui, "suche-name", &mut s.query.names, width, fresh);
        });
        ui.horizontal(|ui| {
            caption(ui, "Text im Inhalt");
            enter |= field(ui, "suche-text", &mut s.query.text, width, false);
        });
        ui.horizontal(|ui| {
            ui.add_space(96.0);
            ui.checkbox(&mut s.query.match_case, "Groß/klein im Inhalt beachten");
            ui.label(
                RichText::new("Beispiele: *.jpg; *.png  oder  rechnung  oder  2026-??-*")
                    .small()
                    .color(pal.dim),
            );
        });
        ui.horizontal(|ui| {
            caption(ui, "Suchen in");
            enter |= field(ui, "suche-ordner", &mut s.root, width - 130.0, false);
            if ui.button("Aktueller Ordner").clicked() {
                s.root = s.here.display().to_string();
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if running {
                if ui.button("Suche abbrechen").clicked() {
                    s.stop();
                }
            } else if main_button(ui, "Suchen", pal.accent, pal.on_accent, true, false) {
                enter = true;
            }
            if ui.button("Schließen").clicked() {
                act = Act::Close;
            }
            let (text, color) = status(s, pal);
            ui.add(Label::new(RichText::new(text).color(color)).truncate());
        });
        ui.add_space(6.0);

        // Pfeile und Enter gehören der Trefferliste, sobald kein Feld aktiv ist.
        let mut reveal = None;
        if !ui.ctx().text_edit_focused() && !enter && !s.hits.is_empty() {
            let step = ui.input_mut(|i| {
                let mut key = |k| i.consume_key(Modifiers::NONE, k);
                [(Key::ArrowUp, -1i64), (Key::ArrowDown, 1), (Key::PageUp, -15), (Key::PageDown, 15)]
                    .into_iter()
                    .filter(|(k, _)| key(*k))
                    .map(|(_, n)| n)
                    .sum::<i64>()
            });
            if step != 0 {
                let last = s.hits.len() as i64 - 1;
                s.cursor = (s.cursor as i64 + step).clamp(0, last) as usize;
                reveal = Some(s.cursor);
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                act = go_to(&s.hits[s.cursor]);
            }
        }
        let (hits, cursor, root) = (&s.hits, &mut s.cursor, &s.query.root);
        table(ui, "treffer", hits.len(), 24.0, pal, reveal, |ui, i| {
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
            if i == *cursor {
                ui.painter().rect_filled(rect, 3.0, pal.cursor);
            } else if r.hovered() {
                ui.painter().rect_filled(rect, 3.0, pal.raised);
            }
            let hit = &hits[i];
            let c = split(rect, &[7.0, 1.2, 1.7]);
            let shown = hit.path.strip_prefix(root).unwrap_or(&hit.path).display().to_string();
            cell(ui.painter(), c[0], &shown, if hit.is_dir { pal.folder } else { pal.text }, false);
            let size = if hit.is_dir { "Ordner".to_owned() } else { format::size(hit.size) };
            cell(ui.painter(), c[1], &size, pal.dim, true);
            cell(ui.painter(), c[2], &hit.modified.map(format::date).unwrap_or_default(), pal.dim, false);
            if r.clicked() {
                *cursor = i;
            }
            if r.double_clicked() {
                act = go_to(hit);
            }
        });
        ui.label(
            RichText::new("Enter oder Doppelklick springt zum Treffer. Alt+F7 zeigt die Liste danach wieder.")
                .small()
                .color(pal.dim),
        );
        if enter && !running {
            s.start(ctx);
        }
        act
    })
}

fn go_to(hit: &Hit) -> Act {
    match (hit.path.parent(), hit.path.file_name()) {
        (Some(dir), Some(name)) => Act::GoTo(dir.to_path_buf(), name.to_owned()),
        _ => Act::Keep,
    }
}

fn status(s: &Search, pal: &Palette) -> (String, egui::Color32) {
    let hits = |n: usize| match n {
        1 => "1 Treffer".to_owned(),
        n => format!("{} Treffer", format::number(n as u64)),
    };
    match (&s.running, &s.result) {
        (Some((ctl, _)), _) => (
            format!(
                "{}, {} Einträge geprüft: {}",
                hits(s.hits.len()),
                format::number(ctl.items_done.load(Relaxed)),
                ctl.state().1.display()
            ),
            pal.dim,
        ),
        (None, Some(Err(e))) => (e.clone(), pal.danger),
        (None, Some(Ok(r))) => {
            let mut text = hits(s.hits.len());
            if r.cancelled {
                text += ", Suche abgebrochen";
            }
            if r.limited {
                text += ". Bei so vielen Treffern hört die Suche auf";
            }
            if r.unreadable > 0 {
                text += &format!(". {} nicht lesbar", count(r.unreadable as usize));
            }
            if r.cloud_only > 0 {
                text += &format!(". {} nur in der Cloud, Inhalt nicht durchsucht", count(r.cloud_only as usize));
            }
            (text, pal.dim)
        }
        (None, None) => (String::new(), pal.dim),
    }
}

// ---- Abgleich ----

type Compared = Result<Vec<Row>, String>;

pub struct Sync {
    left: PathBuf,
    right: PathBuf,
    by_content: bool,
    pub direction: Direction,
    pub delete_extra: bool,
    show_same: bool,
    running: Option<(Arc<Control>, Receiver<Compared>)>,
    pub rows: Option<Compared>,
}

impl Sync {
    pub fn new(left: PathBuf, right: PathBuf) -> Self {
        Self {
            left,
            right,
            by_content: false,
            direction: Direction::Both,
            delete_extra: false,
            show_same: false,
            running: None,
            rows: None,
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let ctl = Arc::new(Control::default());
        let (tx, rx) = channel();
        self.running = Some((ctl.clone(), rx));
        self.rows = None;
        let (left, right, content, ctx) = (self.left.clone(), self.right.clone(), self.by_content, ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(sync::compare(&left, &right, content, &ctl));
            ctx.request_repaint();
        });
    }

    pub fn stop(&mut self) {
        if let Some((ctl, _)) = self.running.take() {
            ctl.cancel();
        }
    }

    fn propose(&mut self) {
        if let Some(Ok(rows)) = &mut self.rows {
            sync::propose(rows, self.direction, self.delete_extra);
        }
    }

    fn receive(&mut self) {
        let Some((_, rx)) = &self.running else { return };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("Interner Fehler. Der Vergleich wurde angehalten.".into())
            }
        };
        self.running = None;
        self.rows = Some(result);
        self.propose();
    }
}

fn action_text(action: Action) -> &'static str {
    match action {
        Action::Nothing => "nichts tun",
        Action::CopyRight => "kopieren  →",
        Action::CopyLeft => "←  kopieren",
        Action::RecycleLeft => "links in Papierkorb",
        Action::RecycleRight => "rechts in Papierkorb",
    }
}

fn relation_text(row: &Row) -> String {
    if let Some(note) = &row.note {
        return note.clone();
    }
    match row.relation {
        Relation::Same => "gleich",
        Relation::OnlyLeft => "nur links",
        Relation::OnlyRight => "nur rechts",
        Relation::LeftNewer => "links neuer",
        Relation::RightNewer => "rechts neuer",
        Relation::Differs => "verschieden, gleiches Datum",
        Relation::Clash => "Ordner und Datei mit gleichem Namen",
        Relation::Link => "Link, wird nicht angefasst",
        Relation::Unreadable => "nicht lesbar",
    }
    .to_owned()
}

fn info_text(info: &Option<Info>) -> String {
    match info {
        None => "–".into(),
        Some(i) if i.is_dir => {
            let files = if i.files == 1 { "Datei" } else { "Dateien" };
            format!("Ordner, {} {files}, {}", format::number(i.files), format::size(i.size))
        }
        Some(i) => format!("{}  {}", format::size(i.size), i.modified.map(format::date).unwrap_or_default()),
    }
}

pub fn sync(ctx: &egui::Context, s: &mut Sync, fresh: bool, pal: &Palette) -> Act {
    s.receive();
    if s.running.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    window(ctx, "abgleich", |ui| {
        let mut act = Act::Keep;
        heading(ui, "Ordner abgleichen");
        for (label, path) in [("Links", &s.left), ("Rechts", &s.right)] {
            ui.horizontal(|ui| {
                caption(ui, label);
                ui.add(Label::new(RichText::new(path.display().to_string()).color(pal.dim)).truncate());
            });
        }
        let before = (s.by_content, s.direction, s.delete_extra);
        ui.horizontal(|ui| {
            caption(ui, "Vergleichen");
            ui.selectable_value(&mut s.by_content, false, "nach Größe und Datum");
            ui.selectable_value(&mut s.by_content, true, "nach Inhalt")
                .on_hover_text("Liest gleich große Dateien ganz. Genauer, dauert aber länger.");
        });
        ui.horizontal(|ui| {
            caption(ui, "Richtung");
            ui.selectable_value(&mut s.direction, Direction::Both, "Beide Seiten ergänzen");
            ui.selectable_value(&mut s.direction, Direction::ToRight, "Rechts wie links  →");
            ui.selectable_value(&mut s.direction, Direction::ToLeft, "←  Links wie rechts");
            ui.add_enabled_ui(s.direction != Direction::Both, |ui| {
                ui.checkbox(&mut s.delete_extra, "Überzähliges in den Papierkorb");
            });
        });
        if before.0 != s.by_content {
            // Die alte Liste gilt nicht mehr.
            s.stop();
            s.rows = None;
        }
        if before.1 != s.direction || before.2 != s.delete_extra {
            s.propose();
        }
        ui.add_space(4.0);
        let compared = matches!(s.rows, Some(Ok(_)));
        ui.horizontal(|ui| {
            if s.running.is_some() {
                if ui.button("Vergleich abbrechen").clicked() {
                    s.stop();
                }
            } else if compared {
                if ui.button("Neu vergleichen").clicked() {
                    s.start(ctx);
                }
            } else if main_button(ui, "Vergleichen", pal.accent, pal.on_accent, true, fresh) {
                s.start(ctx);
            }
            ui.checkbox(&mut s.show_same, "Auch Gleiches zeigen");
            match (&s.running, &s.rows) {
                (Some((ctl, _)), _) => {
                    let text = format!(
                        "{} geprüft: {}",
                        count(ctl.items_done.load(Relaxed) as usize),
                        ctl.state().1.display()
                    );
                    ui.add(Label::new(RichText::new(text).color(pal.dim)).truncate());
                }
                (None, Some(Err(e))) => {
                    ui.add(Label::new(RichText::new(e).color(pal.danger)).wrap());
                }
                (None, Some(Ok(_))) => {
                    ui.label(RichText::new("Ein Klick auf eine Aktion ändert sie.").small().color(pal.dim));
                }
                (None, None) => {
                    ui.label(RichText::new("Der Vergleich ändert noch nichts.").small().color(pal.dim));
                }
            }
        });
        ui.add_space(4.0);

        let show_same = s.show_same;
        let mut empty = Vec::new();
        let rows = match &mut s.rows {
            Some(Ok(rows)) => rows,
            _ => &mut empty,
        };
        let shown: Vec<usize> = (0..rows.len())
            .filter(|i| show_same || rows[*i].relation != Relation::Same)
            .collect();
        table(ui, "abgleich-liste", shown.len(), 74.0, pal, None, |ui, i| {
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            if r.hovered() {
                ui.painter().rect_filled(rect, 3.0, pal.raised);
            }
            let row = &mut rows[shown[i]];
            let c = split(rect, &[3.4, 2.5, 1.7, 2.5, 2.2]);
            cell(ui.painter(), c[0], &row.name, pal.text, false);
            cell(ui.painter(), c[1], &info_text(&row.left), pal.dim, false);
            cell(ui.painter(), c[3], &info_text(&row.right), pal.dim, false);
            let bad = row.relation == Relation::Unreadable;
            cell(ui.painter(), c[4], &relation_text(row), if bad { pal.danger } else { pal.dim }, false);
            r.on_hover_text(format!("{}\n{}", row.name, relation_text(row)));

            let allowed = row.allowed();
            let color = match row.action {
                Action::Nothing => pal.dim,
                Action::RecycleLeft | Action::RecycleRight => pal.danger,
                _ if row.replaces_newer() => pal.danger,
                _ => pal.accent,
            };
            if allowed.len() > 1 {
                let click = ui.interact(c[2], ui.scope_id().with(("aktion", shown[i])), Sense::click());
                if click.hovered() {
                    ui.painter().rect_filled(c[2], 3.0, pal.cursor);
                }
                if click.clicked() {
                    let at = allowed.iter().position(|a| *a == row.action).unwrap_or(0);
                    row.action = allowed[(at + 1) % allowed.len()];
                }
            }
            cell(ui.painter(), c[2].shrink2(vec2(4.0, 0.0)), action_text(row.action), color, false);
        });

        let sum = |a: Action| {
            let mut n = (0usize, 0u64);
            for i in rows.iter().filter(|r| r.action == a).filter_map(Row::subject) {
                n = (n.0 + 1, n.1 + i.size);
            }
            n
        };
        let (right, left) = (sum(Action::CopyRight), sum(Action::CopyLeft));
        let bin = sum(Action::RecycleLeft).0 + sum(Action::RecycleRight).0;
        let newer = rows.iter().filter(|r| r.replaces_newer()).count();
        let total = right.0 + left.0 + bin;
        ui.add_space(4.0);
        if compared {
            let text = format!(
                "Nach rechts: {} ({})   ·   Nach links: {} ({})   ·   In den Papierkorb: {}",
                count(right.0),
                format::size(right.1),
                count(left.0),
                format::size(left.1),
                count(bin)
            );
            ui.label(text);
        }
        if newer > 0 {
            ui.colored_label(pal.danger, format!("Achtung: {} ersetzt eine neuere Datei durch eine ältere.", count(newer)));
        } else if compared {
            ui.label(RichText::new("Geänderte Dateien werden ersetzt, die alte Fassung ist dann weg.").small().color(pal.dim));
        } else {
            ui.label("");
        }
        ui.horizontal(|ui| {
            let label = match total {
                1 => "1 Aktion ausführen".to_owned(),
                n => format!("{} Aktionen ausführen", format::number(n as u64)),
            };
            if ui
                .add_enabled(
                    total > 0,
                    Button::new(RichText::new(label).color(pal.on_accent).strong()).fill(pal.accent),
                )
                .clicked()
            {
                act = Act::Sync(std::mem::take(rows));
            }
            if ui.button("Abbrechen").clicked() {
                act = Act::Close;
            }
        });
        act
    })
}

// ---- Netzwerk ----

pub enum Reply {
    Server(Server),
    Searched(Result<(), String>),
    Shares(String, Shares),
}

type Shares = Result<Vec<String>, Refused>;

#[derive(Default)]
pub struct Network {
    pub address: String,
    pub servers: Vec<Server>,
    pub searching: bool,
    pub failed: Option<String>,
    /// Ausgewählter Computer und seine Freigaben.
    pub open: Option<(String, Option<Shares>)>,
    pub channel: Option<(Sender<Reply>, Receiver<Reply>)>,
}

impl Network {
    fn ask(&mut self, ctx: &egui::Context, work: impl FnOnce(&dyn Fn(Reply)) + Send + 'static) {
        let (tx, _) = self.channel.get_or_insert_with(channel);
        let (tx, ctx) = (tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            work(&|reply| {
                let _ = tx.send(reply);
                ctx.request_repaint();
            });
        });
    }

    fn find_servers(&mut self, ctx: &egui::Context) {
        self.servers.clear();
        self.failed = None;
        self.searching = true;
        self.ask(ctx, |send| {
            let result = network::servers(&mut |server| send(Reply::Server(server)));
            send(Reply::Searched(result));
        });
    }

    fn show_shares(&mut self, ctx: &egui::Context, server: String, login: bool) {
        self.open = Some((server.clone(), None));
        self.ask(ctx, move |send| {
            let result = network::shares(&server, login);
            send(Reply::Shares(server, result));
        });
    }

    fn receive(&mut self) {
        let Some((_, rx)) = &self.channel else { return };
        while let Ok(reply) = rx.try_recv() {
            match reply {
                Reply::Server(server) => {
                    if !self.servers.contains(&server) {
                        self.servers.push(server);
                        self.servers.sort_by_key(|s| s.name.to_lowercase());
                    }
                }
                Reply::Searched(result) => {
                    self.searching = false;
                    self.failed = result.err();
                }                Reply::Shares(server, result) => {
                    if let Some((open, shares)) = &mut self.open {
                        // Antworten zu einem früheren Klick zählen nicht mehr.
                        if *open == server {
                            *shares = Some(result);
                        }
                    }
                }
            }
        }
    }
}

pub fn network(ctx: &egui::Context, s: &mut Network, fresh: bool, pal: &Palette) -> Act {
    s.receive();
    if fresh {
        s.find_servers(ctx);
    }
    window(ctx, "netzwerk", |ui| {
        let mut act = Act::Keep;
        heading(ui, "Netzwerk");
        let mut enter = false;
        ui.horizontal(|ui| {
            caption(ui, "Adresse");
            let width = ui.available_width() - 100.0;
            enter = field(ui, "netzwerk-adresse", &mut s.address, width, fresh);
            enter |= main_button(ui, "Öffnen", pal.accent, pal.on_accent, !s.address.trim().is_empty(), false);
        });
        ui.horizontal(|ui| {
            ui.add_space(96.0);
            ui.label(RichText::new(r"Zum Beispiel \\nas oder \\nas\filme").small().color(pal.dim));
        });
        if enter && !s.address.trim().is_empty() {
            match network::parse(&s.address) {
                // Nur der Computer: erst seine Freigaben zeigen.
                Some(p) if !p[2..].contains('\\') => s.show_shares(ctx, p, false),
                Some(p) => act = Act::Connect(PathBuf::from(p)),
                None => {
                    let message = "Das ist keine gültige Netzwerkadresse.".into();
                    s.open = Some((s.address.clone(), Some(Err(Refused { message, login: false }))));
                }
            }
        }
        ui.add_space(8.0);

        let mut chosen = None;
        let height = ui.available_height() - 44.0;
        ui.columns(2, |col| {
            let ui = &mut col[0];
            ui.set_height(height);
            ui.horizontal(|ui| {
                ui.strong("Computer");
                if s.searching {
                    ui.label(RichText::new("Windows sucht, das kann eine Minute dauern …").color(pal.dim));
                } else if ui.button("Neu suchen").clicked() {
                    s.find_servers(ctx);
                }
            });
            if let Some(e) = &s.failed {
                ui.add(Label::new(RichText::new(e).color(pal.danger)).wrap());
            } else if s.servers.is_empty() && !s.searching {
                let text = "Windows findet keinen Computer im Netzwerk. Router und Drucker stehen hier nicht. \
                            Kennst du die Adresse, gib sie oben ein.";
                ui.add(Label::new(RichText::new(text).color(pal.dim)).wrap());
            }
            ScrollArea::vertical().id_salt("computer").auto_shrink([false, true]).show(ui, |ui| {
                for server in &s.servers {
                    let open = s.open.as_ref().is_some_and(|(o, _)| *o == server.path);
                    if ui.selectable_label(open, &server.name).on_hover_text(&server.path).clicked() {
                        chosen = Some((server.path.clone(), false));
                    }
                }
            });

            let ui = &mut col[1];
            ui.set_height(height);
            let Some((server, shares)) = &s.open else {
                ui.label(RichText::new("Wähle links einen Computer.").color(pal.dim));
                return;
            };
            ui.add(Label::new(RichText::new(format!("Freigaben auf {}", server.trim_matches('\\'))).strong()).truncate());
            match shares {
                None => {
                    ui.label(RichText::new("Wird abgefragt …").color(pal.dim));
                }
                Some(Err(e)) => {
                    ui.add(Label::new(RichText::new(&e.message).color(pal.danger)).wrap());
                    if e.login && ui.button("Anmelden …").on_hover_text("Windows fragt nach Benutzername und Passwort").clicked() {
                        chosen = Some((server.clone(), true));
                    }
                }
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(RichText::new("Dieser Computer gibt keine Ordner frei.").color(pal.dim));
                }
                Some(Ok(list)) => {
                    ScrollArea::vertical().id_salt("freigaben").auto_shrink([false, true]).show(ui, |ui| {
                        for share in list {
                            if ui.selectable_label(false, share).clicked() {
                                act = Act::Connect(PathBuf::from(format!(r"{server}\{share}")));
                            }
                        }
                    });
                }
            }
        });
        if let Some((server, login)) = chosen {
            s.show_shares(ctx, server, login);
        }
        ui.horizontal(|ui| {
            if ui.button("Schließen").clicked() {
                act = Act::Close;
            }
            ui.label(RichText::new("Tipp: Oft genutzte Freigaben mit Strg+D als Favorit speichern.").small().color(pal.dim));
        });
        act
    })
}