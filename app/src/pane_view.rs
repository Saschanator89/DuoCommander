//! Zeichnet ein Ordnerfenster und meldet, was der Benutzer angeklickt hat.

use crate::pane::{Pane, Tab};
use crate::theme::Palette;
use crate::thumbs::{self, Thumbs};
use duo_core::clouds::Cloud;
use duo_core::drives::Drive;
use duo_core::folders::Folder;
use duo_core::listing::{Column, Entry};
use duo_core::{archive, format, preview, sys, thumbnail};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Key, Painter, PointerButton, Rect, RichText,
    ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, TextureHandle, Ui,
};
use eframe::egui::text::{LayoutJob, TextWrapping};
use std::path::PathBuf;

const ROW: f32 = 23.0;
const FONT: FontId = FontId::proportional(13.5);
const EXT_W: f32 = 58.0;
const SIZE_W: f32 = 82.0;
const DATE_W: f32 = 122.0;
/// So viel Platz soll für Symbol und Name mindestens bleiben.
const NAME_MIN: f32 = 180.0;

/// Inhalt der Leiste über den Tabs.
#[derive(Clone, Default, PartialEq)]
pub struct Places {
    pub drives: Vec<Drive>,
    pub folders: Vec<Folder>,
    pub clouds: Vec<Cloud>,
}

pub enum Cmd {
    Activate,
    /// Klick auf eine freie Stelle.
    Deselect,
    /// Text aus der Pfadzeile.
    GoTo(String),
    Drive(PathBuf),
    OpenRow(usize),
    /// Diese Zeile wird mit der Maus gezogen.
    Drag(usize),
    SwitchTab(usize),
    CloseTab(usize),
    NewTab,
    Sort(Column),
    /// Dasselbe wie die Taste.
    Press(Key),
    MarkAll,
    Reload,
    OpenWith(PathBuf),
    ShowInExplorer(PathBuf),
    Properties(PathBuf),
    CopyText(String),
    Tool(Tool),
}

/// Werkzeuge, erreichbar über Tasten, Menü und Rechtsklick.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    MultiRename,
    Search,
    Sync,
    Pack,
    Unpack,
    Preview,
    Network,
}

pub const TOOLS: [(Tool, &str, &str); 7] = [
    (Tool::MultiRename, "Mehrere umbenennen", "Strg+M"),
    (Tool::Search, "Dateien suchen", "Alt+F7"),
    (Tool::Sync, "Ordner abgleichen", "Strg+S"),
    (Tool::Pack, "ZIP erstellen", "Alt+F5"),
    (Tool::Unpack, "ZIP entpacken", "Alt+F9"),
    (Tool::Preview, "Vorschau", "Strg+Q"),
    (Tool::Network, "Netzwerk", "Strg+N"),
];

/// Menü für einen Eintrag. Es wirkt auf alles Markierte oder, ohne
/// Markierung, auf die angeklickte Zeile.
fn entry_menu(ui: &mut Ui, tab: &Tab, row: usize, cmds: &mut Vec<Cmd>) {
    let targets = tab.targets();
    let Some(entry) = tab.entry(row) else {
        folder_menu(ui, tab, cmds);
        return;
    };
    let path = tab.path.join(&entry.name);
    let single = targets.len() == 1;
    let file = !entry.is_dir;
    ui.set_min_width(230.0);
    if !single {
        ui.weak(format!("{} Einträge markiert", format::number(targets.len() as u64)));
    }
    if tab.archive.is_some() {
        if single && item(ui, "Öffnen", "Enter") {
            cmds.push(Cmd::OpenRow(row));
        }
        if single && file && item(ui, "Ansehen", "F3") {
            cmds.push(Cmd::Press(Key::F3));
        }
        if item(ui, "Entpacken zur anderen Seite", "F5") {
            cmds.push(Cmd::Press(Key::F5));
        }
        return;
    }
    if single {
        if item(ui, "Öffnen", "Enter") {
            cmds.push(Cmd::OpenRow(row));
        }
        if file {
            if item(ui, "Öffnen mit …", "") {
                cmds.push(Cmd::OpenWith(path.clone()));
            }
            if item(ui, "Ansehen", "F3") {
                cmds.push(Cmd::Press(Key::F3));
            }
            if item(ui, "Bearbeiten", "F4") {
                cmds.push(Cmd::Press(Key::F4));
            }
        }
        ui.separator();
    }
    if item(ui, "Kopieren zur anderen Seite", "F5") {
        cmds.push(Cmd::Press(Key::F5));
    }
    if item(ui, "Verschieben zur anderen Seite", "F6") {
        cmds.push(Cmd::Press(Key::F6));
    }
    if item(ui, if single { "Umbenennen" } else { "Alle umbenennen" }, "F2") {
        cmds.push(Cmd::Press(Key::F2));
    }
    if item(ui, "ZIP erstellen", "Alt+F5") {
        cmds.push(Cmd::Tool(Tool::Pack));
    }
    if single && file && archive::is_zip_name(&path) && item(ui, "ZIP entpacken", "Alt+F9") {
        cmds.push(Cmd::Tool(Tool::Unpack));
    }
    if item(ui, "In den Papierkorb", "Entf") {
        cmds.push(Cmd::Press(Key::F8));
    }
    ui.separator();
    if item(ui, if single { "Pfad kopieren" } else { "Pfade kopieren" }, "") {
        let lines: Vec<String> = targets.iter().map(|p| p.display().to_string()).collect();
        cmds.push(Cmd::CopyText(lines.join("\r\n")));
    }
    if single {
        if item(ui, "Im Explorer zeigen", "") {
            cmds.push(Cmd::ShowInExplorer(path.clone()));
        }
        if item(ui, "Eigenschaften", "") {
            cmds.push(Cmd::Properties(path));
        }
    }
}

/// Menü für den angezeigten Ordner selbst.
fn folder_menu(ui: &mut Ui, tab: &Tab, cmds: &mut Vec<Cmd>) {
    let real = tab.archive.is_none();
    ui.set_min_width(230.0);
    if real && item(ui, "Neuer Ordner", "F7") {
        cmds.push(Cmd::Press(Key::F7));
    }
    if real && item(ui, "Dateien suchen", "Alt+F7") {
        cmds.push(Cmd::Tool(Tool::Search));
    }
    if item(ui, "Alles markieren", "Strg+A") {
        cmds.push(Cmd::MarkAll);
    }
    if item(ui, "Neu laden", "Strg+R") {
        cmds.push(Cmd::Reload);
    }
    ui.separator();
    if item(ui, "Pfad kopieren", "") {
        cmds.push(Cmd::CopyText(tab.path.display().to_string()));
    }
    if !real {
        return;
    }
    if item(ui, "Im Explorer zeigen", "") {
        cmds.push(Cmd::ShowInExplorer(tab.path.clone()));
    }
    if item(ui, "Eigenschaften", "") {
        cmds.push(Cmd::Properties(tab.path.clone()));
    }
}

fn item(ui: &mut Ui, label: &str, key: &str) -> bool {
    ui.add(egui::Button::new(label).shortcut_text(key)).clicked()
}

pub fn path_id(side: usize) -> egui::Id {
    egui::Id::unique(("pfadzeile", side))
}

pub fn show(
    ui: &mut Ui,
    side: usize,
    pane: &mut Pane,
    active: bool,
    places: &Places,
    thumbs: &mut Thumbs,
    pal: &Palette,
) -> Vec<Cmd> {
    let mut cmds = Vec::new();
    pane.tab_mut().area = ui.max_rect();
    // Liegt unter allem: bekommt nur Klicks, die kein Knopf und keine Zeile will.
    let free = ui.interact(ui.max_rect(), ui.scope_id().with(("frei", side)), Sense::click());
    if free.clicked() {
        cmds.push(click_beside(ui));
    }
    ui.spacing_mut().item_spacing.y = 4.0;
    drive_bar(ui, pane.tab(), places, thumbs, pal, &mut cmds);
    tab_bar(ui, side, pane, active, pal, &mut cmds);
    path_line(ui, side, pane.tab_mut(), &mut cmds);

    let frame = egui::Frame::new()
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, if active { pal.accent } else { pal.line }))
        .corner_radius(6)
        .inner_margin(1);
    let status_h = 22.0;
    let height = (ui.available_height() - status_h - 6.0).max(60.0);
    frame.show(ui, |ui| {
        ui.set_height(height - 2.0);
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        header(ui, pane.tab(), pal, &mut cmds);
        list(ui, side, pane.tab_mut(), active, thumbs, pal, &mut cmds);
    });
    status(ui, pane.tab(), places, pal, status_h);
    cmds
}

/// Mit Strg oder Umschalt daneben geklickt: vermutlich verrutscht, die mühsam
/// gesammelte Markierung bleibt dann, wie im Explorer.
fn click_beside(ui: &Ui) -> Cmd {
    let m = ui.input(|i| i.modifiers);
    if m.ctrl || m.shift {
        Cmd::Activate
    } else {
        Cmd::Deselect
    }
}

fn drive_bar(ui: &mut Ui, tab: &Tab, places: &Places, thumbs: &mut Thumbs, pal: &Palette, cmds: &mut Vec<Cmd>) {
    let Places { drives, folders, clouds } = places;
    // Es leuchtet nur der genaueste Knopf, zum Beispiel Desktop und nicht auch noch C:.
    let folder = folders.iter().find(|f| tab.path.starts_with(&f.path));
    let cloud = clouds.iter().find(|c| folder.is_none() && tab.path.starts_with(&c.path));
    let current = sys::root_of(&tab.path).filter(|_| folder.is_none() && cloud.is_none());
    let remote = current.as_ref().is_some_and(|r| r.to_string_lossy().starts_with(r"\\"));
    // Auf schmalen Seiten nur Symbole, sonst bliebe kaum Platz für die Dateien.
    let narrow = ui.available_width() < 420.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().button_padding = vec2(6.0, 2.0);
        ui.spacing_mut().item_spacing.x = 4.0;
        if drives.is_empty() {
            ui.label(RichText::new("Laufwerke werden gesucht …").color(pal.dim));
        }
        let mut button = |ui: &mut Ui, key: thumbs::Key, label: &str, selected: bool, hint: String| {
            let text = RichText::new(label).size(13.5).color(if selected { pal.accent } else { pal.text });
            let icon = thumbs.get(key).map(|t| egui::Image::new((t.id(), vec2(16.0, 16.0))));
            let button = match icon {
                Some(icon) if narrow && label.len() > 1 => egui::Button::new(icon),
                Some(icon) => egui::Button::new((icon, text)),
                None => egui::Button::new(text),
            };
            ui.add(button.selected(selected)).on_hover_text(hint).clicked()
        };
        let place = |path: &PathBuf| thumbs::Key::Place(path.clone());
        for d in drives {
            let hint = match d.space {
                Some((free, total)) => {
                    format!("{}\n{} von {} frei", d.label, format::size(free), format::size(total))
                }
                None => format!("{}\nKein Datenträger", d.label),
            };
            let selected = current.as_ref() == Some(&d.root);
            if button(ui, place(&d.root), &d.letter.to_string(), selected, hint) {
                cmds.push(Cmd::Drive(d.root.clone()));
            }
        }
        for f in folders {
            if button(ui, place(&f.path), f.name, folder == Some(f), format!("{}\n{}", f.name, f.path.display())) {
                cmds.push(Cmd::Drive(f.path.clone()));
            }
        }
        for c in clouds {
            if button(ui, place(&c.path), &c.name, cloud == Some(c), format!("{}\n{}", c.name, c.path.display())) {
                cmds.push(Cmd::Drive(c.path.clone()));
            }
        }
        let hint = "Netzwerk\nComputer und Freigaben zeigen (Strg+N)".to_owned();
        if button(ui, thumbs::Key::Network, "Netzwerk", remote, hint) {
            cmds.push(Cmd::Tool(Tool::Network));
        }
    });
}

fn tab_bar(ui: &mut Ui, side: usize, pane: &Pane, active: bool, pal: &Palette, cmds: &mut Vec<Cmd>) {
    ScrollArea::horizontal()
        .id_salt(("tabs", side))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (i, tab) in pane.tabs.iter().enumerate() {
                    let current = i == pane.active;
                    let title: String = tab.title();
                    let short: String = if title.chars().count() > 24 {
                        title.chars().take(23).chain(['…']).collect()
                    } else {
                        title
                    };
                    let close_w = if pane.tabs.len() > 1 { 18.0 } else { 0.0 };
                    let color = if current { pal.text } else { pal.dim };
                    let galley = ui.painter().layout_no_wrap(short, FONT, color);
                    let size = vec2(galley.size().x + 20.0 + close_w, 25.0);
                    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                    let r = r.on_hover_text(tab.path.display().to_string());
                    let fill = if current {
                        pal.panel
                    } else if r.hovered() {
                        pal.raised
                    } else {
                        pal.bg
                    };
                    let p = ui.painter();
                    p.rect(rect, 5.0, fill, Stroke::new(1.0, pal.line), StrokeKind::Inside);
                    if current {
                        let bar = Rect::from_min_size(
                            rect.min + vec2(5.0, 0.0),
                            vec2(rect.width() - 10.0, 2.0),
                        );
                        p.rect_filled(bar, 1.0, if active { pal.accent } else { pal.dim });
                    }
                    let y = rect.center().y - galley.size().y / 2.0;
                    p.galley(pos2(rect.min.x + 10.0, y), galley, color);
                    if close_w > 0.0 {
                        let area = Rect::from_center_size(
                            pos2(rect.max.x - 13.0, rect.center().y),
                            vec2(16.0, 18.0),
                        );
                        let x = ui.interact(area, r.id.with("x"), Sense::click());
                        let stroke = Stroke::new(1.4, if x.hovered() { pal.danger } else { pal.dim });
                        let c = area.center();
                        ui.painter().line_segment([c - vec2(3.5, 3.5), c + vec2(3.5, 3.5)], stroke);
                        ui.painter().line_segment([c - vec2(3.5, -3.5), c + vec2(3.5, -3.5)], stroke);
                        if x.on_hover_text("Tab schließen (Strg+W)").clicked() {
                            cmds.push(Cmd::CloseTab(i));
                            continue;
                        }
                    }
                    if r.clicked() {
                        cmds.push(Cmd::SwitchTab(i));
                    }
                    if r.clicked_by(PointerButton::Middle) {
                        cmds.push(Cmd::CloseTab(i));
                    }
                    r.context_menu(|ui| {
                        if item(ui, "Neuer Tab", "Strg+T") {
                            cmds.push(Cmd::NewTab);
                        }
                        if pane.tabs.len() > 1 && item(ui, "Tab schließen", "Strg+W") {
                            cmds.push(Cmd::CloseTab(i));
                        }
                        if item(ui, "Pfad kopieren", "") {
                            cmds.push(Cmd::CopyText(tab.path.display().to_string()));
                        }
                    });
                }
                if ui.button("+").on_hover_text("Neuer Tab (Strg+T)").clicked() {
                    cmds.push(Cmd::NewTab);
                }
            });
        });
}

fn path_line(ui: &mut Ui, side: usize, tab: &mut Tab, cmds: &mut Vec<Cmd>) {
    let id = path_id(side);
    let r = ui.add(
        TextEdit::singleline(&mut tab.path_text)
            .id(id)
            .font(FONT)
            .margin(vec2(8.0, 4.0))
            .desired_width(f32::INFINITY),
    );
    if r.gained_focus() {
        cmds.push(Cmd::Activate);
    }
    r.context_menu(|ui| {
        if item(ui, "Pfad kopieren", "") {
            cmds.push(Cmd::CopyText(tab.path.display().to_string()));
        }
        if item(ui, "Im Explorer zeigen", "") {
            let path = tab.archive.as_ref().map_or(&tab.path, |(zip, _)| zip);
            cmds.push(Cmd::ShowInExplorer(path.clone()));
        }
    });
    if r.lost_focus() {
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            cmds.push(Cmd::GoTo(tab.path_text.clone()));
        }
        tab.path_text = tab.path.display().to_string();
    }
}

/// Spaltenbereiche einer Zeile: Name, Endung, Größe, Datum. Wird es für den
/// Namen eng, fällt erst die Endung weg, dann das Datum. Die Breite ist dann 0.
fn columns(rect: Rect) -> [Rect; 4] {
    let right = rect.max.x - 8.0;
    let cut = |x0: f32, x1: f32| Rect::from_min_max(pos2(x0, rect.min.y), pos2(x1.max(x0), rect.max.y));
    let left = rect.min.x + 8.0;
    let mut date = right - DATE_W;
    let mut size = date - 12.0 - SIZE_W;
    let mut ext = size - 6.0 - EXT_W;
    let mut ext_w = EXT_W;
    if ext - 6.0 - left < NAME_MIN {
        (ext, ext_w) = (size, 0.0);
    }
    if ext - 6.0 - left < NAME_MIN {
        date = right;
        size = right - SIZE_W;
        ext = size;
    }
    [cut(left, ext - 6.0), cut(ext, ext + ext_w), cut(size, size + SIZE_W), cut(date, right)]
}

pub(crate) fn cell(p: &Painter, rect: Rect, text: &str, color: Color32, right: bool) {
    if text.is_empty() || rect.width() < 4.0 {
        return;
    }
    let mut job = LayoutJob::simple_singleline(text.to_owned(), FONT, color);
    job.wrap = TextWrapping::truncate_at_width(rect.width());
    let galley = p.layout_job(job);
    let x = if right {
        rect.max.x - galley.size().x
    } else {
        rect.min.x
    };
    p.galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
}

fn header(ui: &mut Ui, tab: &Tab, pal: &Palette, cmds: &mut Vec<Cmd>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
    ui.painter().rect_filled(rect, 5.0, pal.raised);
    // Rechts sitzt in der Liste der Rollbalken.
    let mut inner = rect;
    inner.max.x -= ui.spacing().scroll.allocated_width();
    let cols = columns(inner);
    for (column, label, right, area) in [
        (Column::Name, "Name", false, cols[0]),
        (Column::Ext, "Endung", false, cols[1]),
        (Column::Size, "Größe", true, cols[2]),
        (Column::Date, "Datum", false, cols[3]),
    ] {
        if area.width() < 1.0 {
            continue;
        }
        let r = ui.interact(area, ui.scope_id().with(("spalte", label)), Sense::click());
        let selected = tab.sort.column == column;
        let color = if selected || r.hovered() { pal.text } else { pal.dim };
        let mut text_area = area;
        if selected {
            let c = if right {
                text_area.max.x -= 12.0;
                pos2(area.max.x - 4.0, area.center().y)
            } else {
                let w = ui
                    .painter()
                    .layout_no_wrap(label.to_owned(), FONT, color)
                    .size()
                    .x;
                pos2(area.min.x + w + 9.0, area.center().y)
            };
            let d = if tab.sort.descending { 2.5 } else { -2.5 };
            ui.painter().add(Shape::convex_polygon(
                vec![c + vec2(-4.0, -d), c + vec2(4.0, -d), c + vec2(0.0, d)],
                pal.accent,
                Stroke::NONE,
            ));
        }
        cell(ui.painter(), text_area, label, color, right);
        if r.clicked() {
            cmds.push(Cmd::Sort(column));
        }
    }
}

/// Was vor dem Namen steht.
enum Mark {
    /// Verkleinertes Bild, füllt den Platz aus.
    Picture(TextureHandle),
    /// Symbol von Windows, wird nicht vergrößert.
    Icon(TextureHandle),
}

/// Kleines Bild oder Programmsymbol einer Datei. `None` bei Ordnern und solange
/// noch nichts geladen ist.
fn mark(tab: &Tab, row: usize, thumbs: &mut Thumbs) -> Option<Mark> {
    let e = tab.entry(row)?;
    if e.is_dir {
        return None;
    }
    let file = || thumbs::File { path: tab.path.join(&e.name), size: e.size, modified: e.modified };
    // In ZIPs und bei Links zählt nur die Endung.
    let real = tab.archive.is_none() && !e.is_link;
    if real && preview::is_image(&e.ext) {
        if let Some(t) = thumbs.get(thumbs::Key::Picture(file())) {
            return Some(Mark::Picture(t));
        }
    }
    let key = if real && thumbnail::has_own_icon(&e.ext) {
        thumbs::Key::Own(file())
    } else {
        thumbs::Key::Type(e.ext.to_lowercase())
    };
    thumbs.get(key).map(Mark::Icon)
}

fn list(
    ui: &mut Ui,
    side: usize,
    tab: &mut Tab,
    active: bool,
    thumbs: &mut Thumbs,
    pal: &Palette,
    cmds: &mut Vec<Cmd>,
) {
    let height = ui.available_height();
    tab.visible_rows = ((height / ROW) as usize).max(1);
    let mut area = ScrollArea::vertical()
        .id_salt(("liste", side, tab.id))
        .auto_shrink(false);
    if std::mem::take(&mut tab.scroll_to_cursor) {
        let top = tab.cursor as f32 * ROW;
        let offset = tab.scroll.min(top).max(top + ROW - height);
        area = area.vertical_scroll_offset(offset.max(0.0));
    }
    let rows = tab.rows();
    let output = area.show_rows(ui, ROW, rows, |ui, range| {
        for row in range {
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
            let mark = mark(tab, row, thumbs);
            draw_row(ui.painter(), rect, tab, row, mark.as_ref(), active, r.hovered(), pal);
            // Schon beim Drücken reagieren, das fühlt sich direkter an.
            if r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                cmds.push(Cmd::Activate);
                let m = ui.input(|i| i.modifiers);
                if m.shift {
                    tab.mark_range(row);
                } else {
                    if m.ctrl {
                        tab.toggle_mark(row);
                    }
                    tab.move_cursor(row);
                }
                tab.scroll_to_cursor = false;
            }
            if r.drag_started_by(PointerButton::Primary) {
                cmds.push(Cmd::Drag(row));
            }
            if r.double_clicked() && !ui.input(|i| i.modifiers.any()) {
                cmds.push(Cmd::OpenRow(row));
            }
            if r.secondary_clicked() {
                cmds.push(Cmd::Activate);
                // Wie im Explorer: Ein Rechtsklick neben die Markierung hebt
                // sie auf, damit das Menü nie andere Einträge trifft.
                if !tab.entry(row).is_some_and(|e| tab.marked.contains(&e.name)) {
                    tab.marked.clear();
                }
                tab.move_cursor(row);
                tab.scroll_to_cursor = false;
            }
            r.context_menu(|ui| entry_menu(ui, tab, row, cmds));
        }
    });
    tab.scroll = output.state.clamped_offset().y;
    tab.list_area = output.inner_rect;

    // Klick auf die leere Fläche aktiviert die Seite und hebt die Auswahl auf.
    let used = rows as f32 * ROW;
    let mut rest = output.inner_rect;
    rest.min.y += used;
    if rest.height() > 1.0 {
        let r = ui.interact(rest, ui.scope_id().with(("leer", side)), Sense::click());
        if r.clicked() || r.secondary_clicked() {
            cmds.push(click_beside(ui));
        }
        r.context_menu(|ui| folder_menu(ui, tab, cmds));
        if tab.view.is_empty() && rest.height() > 40.0 {
            let text = if tab.navigating.is_some() {
                "Wird geladen …"
            } else if !tab.filter.is_empty() {
                "Kein Treffer. Esc löscht den Filter."
            } else if tab.entries.is_empty() {
                "Dieser Ordner ist leer."
            } else {
                "Hier gibt es nur versteckte Einträge. Strg+H zeigt sie."
            };
            ui.painter().text(
                rest.center_top() + vec2(0.0, 28.0),
                Align2::CENTER_CENTER,
                text,
                FONT,
                pal.dim,
            );
        }
    }
}

/// Wohin etwas an dieser Stelle fiele: in den Ordner unter der Maus, sonst in
/// den angezeigten Ordner. Dazu die Fläche zum Hervorheben.
pub fn drop_place(tab: &Tab, pos: egui::Pos2) -> Option<(PathBuf, Rect)> {
    if !tab.area.contains(pos) {
        return None;
    }
    let list = tab.list_area;
    if list.contains(pos) {
        let row = ((pos.y - list.min.y + tab.scroll) / ROW) as usize;
        if let Some(e) = tab.entry(row).filter(|e| e.is_dir) {
            let top = list.min.y + row as f32 * ROW - tab.scroll;
            let rect = Rect::from_min_size(pos2(list.min.x, top), vec2(list.width(), ROW));
            return Some((tab.path.join(&e.name), rect.intersect(list)));
        }
    }
    Some((tab.path.clone(), list))
}

#[allow(clippy::too_many_arguments)]
fn draw_row(
    p: &Painter,
    rect: Rect,
    tab: &Tab,
    row: usize,
    mark: Option<&Mark>,
    active: bool,
    hovered: bool,
    pal: &Palette,
) {
    let entry = tab.entry(row);
    let marked = entry.is_some_and(|e| tab.marked.contains(&e.name));
    let cursor = row == tab.cursor && !tab.idle;
    if marked {
        p.rect_filled(rect, 0.0, pal.marked_bg);
        p.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, ROW)), 0.0, pal.accent);
    }
    if cursor && active {
        let body = Rect::from_min_max(rect.min + vec2(if marked { 3.0 } else { 0.0 }, 0.0), rect.max);
        p.rect_filled(body, 0.0, pal.cursor);
    } else if cursor {
        p.rect_stroke(rect, 0.0, Stroke::new(1.0, pal.line), StrokeKind::Inside);
    } else if hovered {
        p.rect_filled(rect, 0.0, pal.raised.gamma_multiply(0.5));
    }

    let [name, ext, size, date] = columns(rect);
    let icon = Rect::from_center_size(pos2(name.min.x + thumbs::SIZE.x / 2.0, rect.center().y), vec2(15.0, 13.0));
    let name = Rect::from_min_max(pos2(name.min.x + thumbs::SIZE.x + 8.0, name.min.y), name.max);
    let Some(e) = entry else {
        draw_icon(p, icon, true, false, pal.dim);
        cell(p, name, "..", pal.text, false);
        return;
    };
    let fade = |c: Color32| if e.hidden { c.gamma_multiply(0.6) } else { c };
    let text = fade(if marked { pal.marked } else { pal.text });
    let dim = fade(if marked { pal.marked } else { pal.dim });
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    match mark {
        Some(Mark::Picture(t)) => {
            let natural = t.resolution_vec2();
            let scale = (thumbs::SIZE.x / natural.x).min(thumbs::SIZE.y / natural.y);
            p.image(t.id(), Rect::from_center_size(icon.center(), natural * scale), whole, fade(Color32::WHITE));
        }
        Some(Mark::Icon(t)) => {
            // Genau auf Bildschirmpunkte legen, sonst wird das Symbol unscharf.
            let points = p.ctx().pixels_per_point();
            let size = t.resolution_vec2() / points;
            let corner = icon.center() - size / 2.0;
            let corner = pos2((corner.x * points).round() / points, (corner.y * points).round() / points);
            p.image(t.id(), Rect::from_min_size(corner, size), whole, fade(Color32::WHITE));
            if e.is_link {
                link_arrow(p, icon);
            }
        }
        None => draw_icon(p, icon, e.is_dir, e.is_link, fade(if e.is_dir { pal.folder } else { pal.dim })),
    }
    // Ohne eigene Spalte gehört die Endung zum Namen.
    let full = if ext.width() < 1.0 { e.display_name() } else { e.stem.clone() };
    cell(p, name, &full, text, false);
    cell(p, ext, &e.ext, dim, false);
    cell(p, size, &size_text(e), dim, true);
    if let Some(t) = e.modified {
        cell(p, date, &format::date(t), dim, false);
    }
}

fn size_text(e: &Entry) -> String {
    match (e.is_dir, e.is_link) {
        (true, true) => "Link".into(),
        (true, false) => "Ordner".into(),
        _ => format::size(e.size),
    }
}

fn draw_icon(p: &Painter, r: Rect, folder: bool, link: bool, color: Color32) {
    if folder {
        let flap = Rect::from_min_size(r.min, vec2(7.0, 4.0));
        p.rect_filled(flap, 1.0, color);
        p.rect_filled(Rect::from_min_max(r.min + vec2(0.0, 2.0), r.max), 1.5, color);
    } else {
        let sheet = Rect::from_center_size(r.center(), vec2(10.0, 13.0));
        p.rect_stroke(sheet, 1.0, Stroke::new(1.2, color), StrokeKind::Inside);
        for dy in [4.0, 7.0] {
            p.hline(sheet.min.x + 2.5..=sheet.max.x - 2.5, sheet.min.y + dy, Stroke::new(1.0, color));
        }
    }
    if link {
        link_arrow(p, r);
    }
}

/// Kleiner Pfeil als Zeichen für Links und Junctions.
fn link_arrow(p: &Painter, r: Rect) {
    let c = r.right_bottom() - vec2(2.0, 2.0);
    p.circle_filled(c, 4.5, Color32::WHITE);
    let s = Stroke::new(1.3, Color32::from_rgb(20, 90, 105));
    p.line_segment([c + vec2(-2.0, 2.0), c + vec2(2.0, -2.0)], s);
    p.line_segment([c + vec2(-1.0, -2.0), c + vec2(2.0, -2.0)], s);
    p.line_segment([c + vec2(2.0, -2.0), c + vec2(2.0, 1.0)], s);
}

/// Links die Anzahl oder der Filter, rechts der freie Platz des Laufwerks.
fn status(ui: &mut Ui, tab: &Tab, places: &Places, pal: &Palette, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let area = rect.shrink2(vec2(8.0, 0.0));
    let p = ui.painter();
    if !tab.filter.is_empty() {
        p.rect_filled(rect, 5.0, pal.accent);
        let text = format!(
            "Filter: {}    {} von {}    Esc löscht",
            tab.filter,
            format::number(tab.view.len() as u64),
            format::number(tab.entries.len() as u64),
        );
        status_line(p, area, tab, places, &text, pal.on_accent, pal.on_accent);
        return;
    }
    let (mut files, mut folders, mut bytes) = (0u64, 0u64, 0u64);
    let any = tab.visible().any(|e| tab.marked.contains(&e.name));
    for e in tab.visible().filter(|e| !any || tab.marked.contains(&e.name)) {
        if e.is_dir {
            folders += 1;
        } else {
            files += 1;
            bytes += e.size;
        }
    }
    let text = format!(
        "{}{} Ordner, {} {}, {}",
        if any { "Markiert: " } else { "" },
        format::number(folders),
        format::number(files),
        if files == 1 { "Datei" } else { "Dateien" },
        format::size(bytes)
    );
    status_line(p, area, tab, places, &text, if any { pal.marked } else { pal.dim }, pal.dim);
}

fn status_line(p: &Painter, area: Rect, tab: &Tab, places: &Places, text: &str, color: Color32, space_color: Color32) {
    cell(p, area, text, color, false);
    let root = sys::root_of(&tab.path);
    let drive = places.drives.iter().find(|d| root.as_ref() == Some(&d.root));
    let Some((free, total)) = drive.and_then(|d| d.space) else { return };
    // Reicht der Platz nicht, kürzer schreiben oder ganz weglassen.
    let width = |t: &str| p.layout_no_wrap(t.to_owned(), FONT, color).size().x;
    let left = area.width() - width(text) - 12.0;
    let options = [format::space(free, total), format!("{} frei", format::size(free))];
    if let Some(space) = options.iter().find(|t| width(t) <= left) {
        cell(p, area, space, space_color, true);
    }
}
