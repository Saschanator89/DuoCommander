//! Verbindet Ordnerfenster, Tasten, Dialoge und Hintergrundaufträge.

use crate::dialogs::{self, Act, Dialog, Viewer};
use crate::pane::{resolve, Loaded, Pane, Tab};
use crate::pane_view::{self, Cmd, Places, Tool};
use crate::{icon, middle, title};
use crate::preview_view::{PreviewPane, Target};
use crate::theme::{self, Palette};
use crate::thumbs::{self, Thumbs};
use crate::tools;
use duo_core::archive::{self, Extract};
use duo_core::{clouds, drives, folders, network};
use duo_core::error::Problem;
use duo_core::jobs::{self, Job, Outcome, Task};
use duo_core::settings::{self, Settings};
use duo_core::transfer::{Conflict, Kind, Phase, Request};
use duo_core::viewer::{self, Document};
use duo_core::preview::{Picture, Preview};
use duo_core::{batch, format, names, open, sys};
use eframe::egui::{
    self, vec2, Button, CentralPanel, CursorIcon, Event, Frame, Key, Modifiers, Panel,
    ProgressBar, Rect, RichText, Sense, Ui, UiBuilder, ViewportCommand,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Msg {
    Loaded(Loaded),
    Viewed(PathBuf, Result<Document, String>),
    Previewed(u64, Result<Preview, String>),
    /// Kleines Bild für die Dateiliste; `None`, wenn es keines gibt.
    Thumb(thumbs::Key, Option<Picture>),
    /// Name angelegt oder geändert: neu laden und auswählen.
    Named(PathBuf),
    Failed { title: String, text: String },
    Fonts(Vec<Vec<u8>>),
    /// Netzwerkordner ist erreichbar: in diesem Tab öffnen.
    Connected(u64, PathBuf),
}

/// Tastendruck, den nicht egui, sondern die Dateiliste bekommt.
enum Input {
    Key(Key, Modifiers),
    Text(String),
}

struct Running {
    job: Job,
    /// Zeit und Bytes der letzten Sekunden, für die Geschwindigkeit.
    samples: VecDeque<(Instant, u64)>,
    conflict: Option<Conflict>,
    for_all: bool,
    fresh: bool,
}

/// Einträge, die gerade mit der Maus gezogen werden.
struct Drag {
    sources: Vec<PathBuf>,
    base: PathBuf,
    archive: Option<Extract>,
}

/// Inhalt eines ZIPs, der entpackt werden soll; `None` in normalen Ordnern.
fn extract_of(tab: &Tab, targets: &[PathBuf]) -> Option<Extract> {
    tab.archive.clone().map(|(zip, base)| Extract {
        zip,
        base,
        names: targets
            .iter()
            .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
            .collect(),
        dest: PathBuf::new(),
    })
}

pub struct App {
    ctx: egui::Context,
    settings: Settings,
    settings_path: Option<PathBuf>,
    saved: Settings,
    next_save: Instant,
    save_failed: bool,
    panes: [Pane; 2],
    active: usize,
    places: Arc<Mutex<Places>>,
    inputs: Vec<Input>,
    modifiers: Modifiers,
    drag: Option<Drag>,
    dialog: Option<Dialog>,
    dialog_fresh: bool,
    waiting: VecDeque<Dialog>,
    running: Vec<Running>,
    preview: Option<PreviewPane>,
    thumbs: Thumbs,
    icon: egui::TextureHandle,
    /// Letzte Suche, damit die Treffer nach einem Sprung noch da sind.
    search: Option<Box<tools::Search>>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    had_focus: bool,
    east_asian: bool,
    quitting: bool,
    #[cfg(debug_assertions)]
    script: Option<crate::script::Script>,
}

impl App {
    pub fn new(ctx: &egui::Context, settings: Settings, path: Option<PathBuf>, note: Option<String>) -> Self {
        theme::install(ctx);
        theme::apply(ctx, settings.dark);
        let (tx, rx) = channel();
        let places = Arc::new(Mutex::new(Places::default()));
        // Tests setzen die Liste selbst und lassen die echten Laufwerke in Ruhe.
        if cfg!(not(test)) {
            watch_places(ctx.clone(), places.clone());
        }
        let mut waiting = VecDeque::new();
        if let Some(text) = note {
            waiting.push_back(Dialog::Message {
                title: "Einstellungen".into(),
                text,
            });
        }
        Self {
            ctx: ctx.clone(),
            panes: [Pane::restore(&settings.left), Pane::restore(&settings.right)],
            active: settings.active_side,
            saved: settings.clone(),
            settings,
            settings_path: path,
            next_save: Instant::now(),
            save_failed: false,
            places,
            inputs: Vec::new(),
            modifiers: Modifiers::NONE,
            drag: None,
            dialog: None,
            dialog_fresh: false,
            waiting,
            running: Vec::new(),
            preview: None,
            thumbs: Thumbs::new(tx.clone()),
            icon: ctx.load_texture(
                "programm",
                egui::ColorImage::from_rgba_unmultiplied([32, 32], &icon::draw(32)),
                egui::TextureOptions::LINEAR,
            ),
            search: None,
            tx,
            rx,
            had_focus: true,
            east_asian: false,
            quitting: false,
            #[cfg(debug_assertions)]
            script: crate::script::Script::from_env(),
        }
    }

    fn pal(&self) -> &'static Palette {
        theme::palette(self.settings.dark)
    }

    fn open_dialog(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
        self.dialog_fresh = true;
    }

    fn conflict_open(&self) -> bool {
        self.dialog.is_none() && self.running.iter().any(|r| r.conflict.is_some())
    }

    fn in_background(&self, work: impl FnOnce() -> Option<Msg> + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            if let Some(msg) = work() {
                let _ = tx.send(msg);
                ctx.request_repaint();
            }
        });
    }

    fn reload_all(&mut self) {
        for pane in &mut self.panes {
            pane.tab_mut().reload(&self.tx, &self.ctx);
        }
    }

    fn receive(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Loaded(loaded) => {
                    let wants_fonts = matches!(&loaded.result, Ok(c) if c.east_asian);
                    let hidden = self.settings.show_hidden;
                    let tab = self
                        .panes
                        .iter_mut()
                        .flat_map(|p| &mut p.tabs)
                        .find(|t| t.id == loaded.tab);
                    if let Some((path, text)) = tab.and_then(|t| t.accept(loaded, hidden)) {
                        self.waiting.push_back(Dialog::Message {
                            title: "Ordner lässt sich nicht öffnen".into(),
                            text: format!("{}\n\n{text}", path.display()),
                        });
                    }
                    if wants_fonts {
                        self.load_east_asian();
                    }
                }
                Msg::Previewed(generation, result) => {
                    if matches!(&result, Ok(Preview::Text(d)) if east_asian(d)) {
                        self.load_east_asian();
                    }
                    if let Some(p) = &mut self.preview {
                        p.accept(generation, result, &self.ctx);
                    }
                }
                Msg::Thumb(key, picture) => self.thumbs.accept(key, picture, &self.ctx),
                Msg::Viewed(path, result) => {
                    if matches!(&result, Ok(d) if east_asian(d)) {
                        self.load_east_asian();
                    }
                    if let Some(Dialog::Viewer(v)) = &mut self.dialog {
                        if v.path == path {
                            v.hex = matches!(&result, Ok(d) if d.binary);
                            v.doc = Some(result);
                        }
                    }
                }
                Msg::Named(path) => {
                    for pane in &mut self.panes {
                        let tab = pane.tab_mut();
                        if path.parent() == Some(tab.path.as_path()) {
                            tab.select_next = path.file_name().map(Into::into);
                        }
                    }
                    self.reload_all();
                }
                Msg::Failed { title, text } => {
                    self.waiting.push_back(Dialog::Message { title, text });
                    self.reload_all();
                }
                Msg::Connected(id, path) => {
                    if let Some(tab) = self.panes.iter_mut().flat_map(|p| &mut p.tabs).find(|t| t.id == id) {
                        tab.navigate(path, None, &self.tx, &self.ctx);
                    }
                }
                Msg::Fonts(extra) => self.ctx.set_fonts(theme::fonts(extra)),
            }
        }
    }

    fn load_east_asian(&mut self) {
        if !self.east_asian {
            self.east_asian = true;
            self.in_background(|| Some(Msg::Fonts(theme::east_asian_fonts())));
        }
    }

    // ---- Aufträge ----
    fn start(&mut self, task: Task) {
        self.release_watches(&task.touched());

        let ctx = self.ctx.clone();
        self.running.push(Running {
            job: jobs::start(task, move || ctx.request_repaint()),
            samples: VecDeque::new(),
            conflict: None,
            for_all: false,
            fresh: false,
        });
    }

    fn release_watches(&mut self, paths: &[PathBuf]) {
        for tab in self.panes.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.release_watch(paths);
        }
    }

    fn poll_jobs(&mut self) {
        let mut finished = Vec::new();
        self.running.retain_mut(|r| {
            if r.conflict.is_none() {
                if let Ok(c) = r.job.conflicts.try_recv() {
                    r.conflict = Some(c);
                    r.for_all = false;
                    r.fresh = true;
                }
            }
            match r.job.outcome.try_recv() {
                Ok(outcome) => {
                    finished.push((r.job.title, outcome));
                    false
                }
                Err(_) => true,
            }
        });
        if !finished.is_empty() {
            for (title, outcome) in finished {
                self.report(title, outcome);
            }
            self.reload_all();
        }
        if !self.running.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn report(&mut self, title: &str, outcome: Outcome) {
        let r = outcome.report;
        if !r.problems.is_empty() {
            let mut intro = if r.cancelled {
                "Der Vorgang wurde abgebrochen. Davor gab es Probleme:".to_owned()
            } else {
                format!("{} erledigt, aber es gab Probleme:", dialogs::count(r.done as usize))
            };
            if r.skipped > 0 {
                intro = format!("{} übersprungen. {intro}", dialogs::count(r.skipped as usize));
            }
            self.waiting.push_back(Dialog::Problems {
                title: format!("{title}: nicht alles hat geklappt"),
                intro,
                list: r.problems,
            });
        }
        if !outcome.not_recyclable.is_empty() {
            self.waiting.push_back(Dialog::NotRecyclable {
                list: outcome.not_recyclable,
            });
        }
    }

    fn cancel_job(r: &mut Running) {
        r.job.control.cancel();
        if r.conflict.take().is_some() {
            let _ = r.job.answers.send(None);
        }
    }

    // ---- Befehle ----

    fn command(&mut self, key: Key) {
        let tab = self.panes[self.active].tab();
        if tab.navigating.is_some() {
            return;
        }
        let targets = tab.targets();
        let base = tab.path.clone();
        if tab.archive.is_some()
            && matches!(key, Key::F2 | Key::F4 | Key::F6 | Key::F7 | Key::F8 | Key::Delete)
        {
            self.open_dialog(Dialog::Message {
                title: "ZIP-Dateien sind hier nur lesbar".into(),
                text: "Ansehen (F3), Öffnen (Enter) und Entpacken (F5) gehen. Zum Ändern entpacke den Inhalt und erstelle mit Alt+F5 ein neues ZIP.".into(),
            });
            return;
        }
        let archive = extract_of(tab, &targets);
        let current = tab.current().map(|e| (tab.path.join(&e.name), e.is_dir, e.display_name()));
        let nothing = || Dialog::Message {
            title: "Nichts ausgewählt".into(),
            text: "Klicke zuerst einen Eintrag an. Mehrere markierst du mit Strg+Klick.".into(),
        };
        let dialog = match key {
            Key::F1 => Dialog::Help,
            Key::F2 if targets.len() > 1 => return self.tool(Tool::MultiRename),
            Key::F2 => match current {
                Some((path, is_dir, name)) => Dialog::Rename { path, is_dir, name },
                None => nothing(),
            },
            Key::F3 | Key::F4 => match current {
                Some((_, true, _)) => Dialog::Message {
                    title: "Das ist ein Ordner".into(),
                    text: "Ansehen und Bearbeiten geht nur bei Dateien. Enter öffnet den Ordner.".into(),
                },
                Some((path, ..)) if key == Key::F3 => {
                    let file = path.clone();
                    self.in_background(move || Some(Msg::Viewed(file.clone(), viewer::load(&file))));
                    Dialog::Viewer(Viewer {
                        path,
                        doc: None,
                        hex: false,
                        offset: 0.0,
                    })
                }
                Some((path, ..)) => {
                    let editor = self.settings.editor.clone();
                    self.in_background(move || {
                        open::with_editor(&editor, &path).err().map(|text| Msg::Failed {
                            title: "Bearbeiten".into(),
                            text,
                        })
                    });
                    return;
                }
                None => nothing(),
            },
            Key::F7 => Dialog::NewFolder {
                parent: base,
                name: String::new(),
            },
            _ if targets.is_empty() => nothing(),
            Key::F5 | Key::F6 => Dialog::Transfer {
                kind: if key == Key::F5 { Kind::Copy } else { Kind::Move },
                sources: targets,
                base,
                dest: self.panes[1 - self.active].tab().folder().display().to_string(),
                archive,
            },
            Key::F8 => Dialog::Recycle { paths: targets },
            Key::Delete => Dialog::DeleteForever { paths: targets },
            _ => return,
        };
        self.open_dialog(dialog);
    }

    fn tool(&mut self, tool: Tool) {
        if tool == Tool::Preview {
            self.preview = match self.preview {
                Some(_) => None,
                None => Some(PreviewPane::new()),
            };
            return;
        }
        if tool == Tool::Network {
            self.open_dialog(Dialog::Network(Box::default()));
            return;
        }
        let tab = self.panes[self.active].tab();
        let other = self.panes[1 - self.active].tab();
        if tab.navigating.is_some() {
            return;
        }
        let message = |title: &str, text: &str| Dialog::Message {
            title: title.into(),
            text: text.into(),
        };
        let inside = tab.archive.is_some();
        let targets = tab.targets();
        let dialog = match tool {
            Tool::Preview | Tool::Network => return,
            Tool::Unpack => {
                let zip = match &tab.archive {
                    Some((zip, _)) => Some(zip.clone()),
                    None => tab
                        .current()
                        .filter(|e| !e.is_dir)
                        .map(|e| tab.path.join(&e.name))
                        .filter(|p| archive::is_zip_name(p)),
                };
                match zip {
                    Some(zip) => Dialog::Transfer {
                        kind: Kind::Copy,
                        // Ein eigener Ordner, damit sich nichts vermischt.
                        dest: other.folder().join(zip.file_stem().unwrap_or_default()).display().to_string(),
                        archive: Some(Extract {
                            zip: zip.clone(),
                            base: String::new(),
                            names: Vec::new(),
                            dest: PathBuf::new(),
                        }),
                        sources: vec![zip],
                        base: tab.folder().to_path_buf(),
                    },
                    None => message("Kein ZIP ausgewählt", "Klicke zuerst eine ZIP-Datei an."),
                }
            }
            _ if inside => message(
                "Das geht nicht in einer ZIP-Datei",
                "Wechsle zuerst in einen normalen Ordner.",
            ),
            Tool::Search => {
                let mut search = self.search.take().unwrap_or_default();
                search.open_at(&tab.path);

                Dialog::Search(search)
            }
            Tool::Sync if other.archive.is_some() => message(
                "Das geht nicht mit einer ZIP-Datei",
                "Auf beiden Seiten muss ein normaler Ordner offen sein.",
            ),
            Tool::Sync => Dialog::Sync(Box::new(tools::Sync::new(
                self.panes[0].tab().path.clone(),
                self.panes[1].tab().path.clone(),
            ))),
            _ if targets.is_empty() => message(
                "Nichts ausgewählt",
                "Klicke zuerst einen Eintrag an. Mehrere markierst du mit Strg+Klick.",
            ),
            Tool::Pack => {
                let name = match targets.as_slice() {
                    [one] if one.is_dir() => one.file_name(),
                    [one] => one.file_stem(),
                    _ => tab.path.file_name(),
                };
                let name = name.map_or_else(|| "Archiv".into(), |n| n.to_string_lossy().into_owned());
                Dialog::Zip {
                    sources: targets,
                    base: tab.path.clone(),
                    target: other.folder().join(name + ".zip").display().to_string(),
                }
            }
            Tool::MultiRename => {
                // Reihenfolge wie auf dem Bildschirm, danach richtet sich der Zähler.
                let chosen: Vec<_> = targets.iter().filter_map(|p| p.file_name()).collect();
                let picked = |e: &&duo_core::listing::Entry| chosen.contains(&e.name.as_os_str());
                let items: Vec<batch::Item> = tab
                    .visible()
                    .filter(picked)
                    .filter(|e| e.name.to_str().is_some())
                    .map(|e| batch::Item {
                        name: e.display_name(),
                        is_dir: e.is_dir,
                        modified: e.modified,
                    })
                    .collect();
                let mine: std::collections::HashSet<&str> = items.iter().map(|i| i.name.as_str()).collect();
                let others = tab
                    .entries
                    .iter()
                    .map(|e| e.display_name())
                    .filter(|n| !mine.contains(n.as_str()))
                    .collect();
                Dialog::MultiRename(Box::new(tools::MultiRename::new(tab.path.clone(), items, others)))
            }
        };
        self.open_dialog(dialog);
    }

    fn open_row(&mut self, side: usize, row: usize) {
        let tab = self.panes[side].tab_mut();
        if tab.navigating.is_some() {
            return;
        }
        if tab.is_up_row(row) {
            self.go_up(side);
            return;
        }
        let Some(entry) = tab.entry(row) else { return };
        let path = tab.path.join(&entry.name);
        let inside = tab.archive.is_some();
        if entry.is_dir || (!inside && !entry.is_link && archive::is_zip_name(&path)) {
            tab.navigate(path, None, &self.tx, &self.ctx);
        } else if inside {
            self.in_background(move || {
                archive::extract_to_open(&path)
                    .and_then(|file| open::with_default(&file))
                    .err()
                    .map(|text| Msg::Failed {
                        title: "Öffnen".into(),
                        text: format!("{}\n\n{text}", path.display()),
                    })
            });
        } else {
            self.in_background(move || {
                open::with_default(&path).err().map(|text| Msg::Failed {
                    title: "Öffnen".into(),
                    text: format!("{}\n\n{text}", path.display()),
                })
            });
        }
    }

    /// Windows-Fenster im Hintergrund öffnen, Fehler melden.
    fn shell(&self, title: &'static str, path: PathBuf, action: fn(&std::path::Path) -> Result<(), String>) {
        self.in_background(move || {
            action(&path).err().map(|text| Msg::Failed {
                title: title.into(),
                text: format!("{}\n\n{text}", path.display()),
            })
        });
    }

    fn go_up(&mut self, side: usize) {
        let tab = self.panes[side].tab_mut();
        if tab.navigating.is_some() {
            return;
        }
        if let Some(parent) = tab.path.parent().map(PathBuf::from) {
            let from = tab.path.file_name().map(Into::into);
            tab.navigate(parent, from, &self.tx, &self.ctx);
        }
    }

    fn toggle_hidden(&mut self) {
        self.settings.show_hidden = !self.settings.show_hidden;
        self.refresh_views();
    }

    fn refresh_views(&mut self) {
        for tab in self.panes.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.update_view(self.settings.show_hidden);
        }
    }

    fn handle_inputs(&mut self) {
        if self.drag.is_some() {
            // Beim Ziehen zählt nur Esc; andere Tasten könnten die Auswahl ändern.
            let cancel = |i: Input| matches!(i, Input::Key(Key::Escape, _));
            if std::mem::take(&mut self.inputs).into_iter().any(cancel) {
                self.drag = None;
            }
            return;
        }
        for input in std::mem::take(&mut self.inputs) {
            // Ein eben geöffneter Dialog soll keine alten Tasten abbekommen.
            if self.dialog.is_some() {
                break;
            }
            match input {
                Input::Text(text) => self.type_text(&text),
                Input::Key(key, m) => self.press(key, m),
            }
        }
    }

    /// Merkt sich, was gezogen wird. Wie im Explorer: alles Markierte, oder
    /// nur die angefasste Zeile, wenn sie nicht dazugehört.
    fn start_drag(&mut self, side: usize, row: usize) {
        let ctrl = self.ctx.input(|i| i.modifiers.ctrl);
        let tab = self.panes[side].tab_mut();
        let Some(name) = tab.entry(row).map(|e| e.name.clone()) else { return };
        if tab.navigating.is_some() {
            return;
        }
        if ctrl {
            // Der Strg-Klick davor kann die Markierung umgeschaltet haben.
            tab.marked.insert(name);
        } else if !tab.marked.contains(&name) {
            tab.marked.clear();
        }
        let sources = tab.targets();
        self.drag = Some(Drag { archive: extract_of(tab, &sources), base: tab.path.clone(), sources });
    }

    /// Zeigt beim Ziehen, was passieren wird, und fragt nach dem Loslassen nach.
    fn show_drag(&mut self, pal: &Palette) {
        let Some(drag) = &self.drag else { return };
        let (pos, down, m) = self.ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.modifiers));
        let place = pos.and_then(|pos| {
            self.panes.iter().map(Pane::tab).find_map(|tab| Some((tab, pane_view::drop_place(tab, pos)?)))
        });
        // Zurück in denselben Ordner oder in sich selbst: nichts zu tun.
        let place = place.filter(|(tab, (dest, _))| {
            tab.navigating.is_none() && *dest != drag.base && !drag.sources.iter().any(|s| dest.starts_with(s))
        });
        let into_zip = place.as_ref().is_some_and(|(tab, _)| tab.archive.is_some());
        let place = place.map(|(_, place)| place);
        let kind = match &place {
            _ if drag.archive.is_some() || m.ctrl => Kind::Copy,
            _ if m.shift => Kind::Move,
            Some((dest, _)) if sys::root_of(dest) == sys::root_of(&drag.base) => Kind::Move,
            _ => Kind::Copy,
        };

        if !down {
            let drag = self.drag.take();
            let (Some(drag), Some((dest, _))) = (drag, place) else { return };
            self.open_dialog(if into_zip {
                Dialog::Message {
                    title: "Das geht nicht in einer ZIP-Datei".into(),
                    text: duo_core::archive::INTO_ZIP.into(),
                }
            } else {
                Dialog::Transfer {
                    kind,
                    sources: drag.sources,
                    base: drag.base,
                    dest: dest.display().to_string(),
                    archive: drag.archive,
                }
            });
            return;
        }

        let what = match drag.sources.as_slice() {
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => format!("{} Einträge", format::number(many.len() as u64)),
        };
        let painter = self.ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("ziehen")));
        let (text, hint) = match &place {
            Some(_) if into_zip => ("In ein ZIP geht das nicht".to_owned(), ""),
            Some((dest, rect)) => {
                painter.rect_stroke(*rect, 3.0, egui::Stroke::new(2.0, pal.accent), egui::StrokeKind::Inside);
                let name = dest.file_name().map_or_else(|| dest.display().to_string(), |n| n.to_string_lossy().into_owned());
                match (&drag.archive, kind) {
                    (Some(_), _) => (format!("Entpacken nach {name}"), ""),
                    (None, Kind::Move) => (format!("Verschieben nach {name}"), "Mit Strg: kopieren"),
                    (None, Kind::Copy) => (format!("Kopieren nach {name}"), "Mit Umschalt: verschieben"),
                }
            }
            None => ("Zum Ablegen auf die andere Seite oder einen Ordner ziehen".to_owned(), ""),
        };
        let allowed = place.is_some() && !into_zip;
        self.ctx.set_cursor_icon(if allowed { CursorIcon::Grabbing } else { CursorIcon::NotAllowed });
        let Some(pos) = pos else { return };
        let mut job = egui::text::LayoutJob::default();
        let font = |size| egui::FontId::proportional(size);
        job.append(&what, 0.0, egui::TextFormat::simple(font(13.5), pal.text));
        job.append(&format!("\n{text}"), 0.0, egui::TextFormat::simple(font(13.5), if allowed { pal.accent } else { pal.dim }));
        if !hint.is_empty() {
            job.append(&format!("\n{hint}"), 0.0, egui::TextFormat::simple(font(11.5), pal.dim));
        }
        job.wrap.max_width = 320.0;
        let galley = painter.layout_job(job);
        // Am Rand rückt das Schild nach innen, damit es lesbar bleibt.
        let size = galley.size() + vec2(20.0, 14.0);
        let screen = self.ctx.content_rect().shrink(4.0);
        let min = (pos + vec2(16.0, 14.0)).min(screen.max - size).max(screen.min);
        let rect = Rect::from_min_size(min, size);
        painter.rect(rect, 6.0, pal.raised, egui::Stroke::new(1.0, pal.line), egui::StrokeKind::Inside);
        painter.galley(rect.min + vec2(10.0, 7.0), galley, pal.text);
    }

    fn type_text(&mut self, text: &str) {
        let hidden = self.settings.show_hidden;
        let tab = self.panes[self.active].tab_mut();
        if tab.filter.is_empty() && text.trim().is_empty() {
            if text == " " && !tab.idle {
                tab.toggle_mark(tab.cursor);
            }
            return;
        }
        let filter = format!("{}{text}", tab.filter);
        tab.set_filter(filter, hidden);
    }

    fn press(&mut self, key: Key, m: Modifiers) {
        let hidden = self.settings.show_hidden;
        let pane = &mut self.panes[self.active];
        if m.ctrl && !m.alt {
            match key {
                Key::T => pane.new_tab(),
                Key::W => pane.close_tab(pane.active),
                Key::Tab => {
                    let n = pane.tabs.len();
                    let step = if m.shift { n - 1 } else { 1 };
                    pane.switch((pane.active + step) % n);
                }
                Key::A => pane.tab_mut().mark_all(),
                Key::D => self.open_dialog(Dialog::Favorites { cursor: 0 }),
                Key::H => self.toggle_hidden(),
                Key::M => self.tool(Tool::MultiRename),
                Key::N => self.tool(Tool::Network),
                Key::Q => self.tool(Tool::Preview),
                Key::S => self.tool(Tool::Sync),
                Key::R => self.reload_all(),
                Key::L => {
                    let id = pane_view::path_id(self.active);
                    self.ctx.memory_mut(|mem| mem.request_focus(id));
                }
                _ => {}
            }
            return;
        }
        if m.alt && !m.ctrl && !m.shift {
            match key {
                Key::F5 => self.tool(Tool::Pack),
                Key::F7 => self.tool(Tool::Search),
                Key::F9 => self.tool(Tool::Unpack),
                _ => {}
            }
            return;
        }
        if m.alt || m.ctrl {
            return;
        }
        let tab = pane.tab_mut();
        let last = tab.rows().saturating_sub(1);
        let page = tab.visible_rows.saturating_sub(1).max(1);
        let target = match key {
            // Ohne Auswahl holt der erste Druck sie an die alte Stelle zurück.
            Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown | Key::Insert if tab.idle => Some(tab.cursor),
            Key::ArrowUp => Some(tab.cursor.saturating_sub(1)),
            Key::ArrowDown => Some((tab.cursor + 1).min(last)),
            Key::PageUp => Some(tab.cursor.saturating_sub(page)),
            Key::PageDown => Some((tab.cursor + page).min(last)),
            Key::Home => Some(0),
            Key::End => Some(last),
            _ => None,
        };
        if let Some(row) = target {
            if m.shift {
                tab.mark_range(row);
            } else {
                tab.move_cursor(row);
            }
            return;
        }
        match key {
            Key::Tab => self.active = 1 - self.active,
            Key::Enter if tab.idle => {}
            Key::Enter => self.open_row(self.active, self.panes[self.active].tab().cursor),
            Key::Backspace => {
                if tab.filter.is_empty() {
                    self.go_up(self.active);
                } else {
                    let mut filter = tab.filter.clone();
                    filter.pop();
                    tab.set_filter(filter, hidden);
                }
            }
            Key::Escape => {
                if tab.filter.is_empty() {
                    tab.deselect();
                } else {
                    tab.set_filter(String::new(), hidden);
                }
            }
            Key::Insert => {
                tab.toggle_mark(tab.cursor);
                tab.move_cursor(tab.cursor + 1);
            }
            Key::Delete if m.shift => self.command(Key::Delete),
            Key::Delete => self.command(Key::F8),
            Key::F1 | Key::F2 | Key::F3 | Key::F4 | Key::F5 | Key::F6 | Key::F7 | Key::F8 if !m.shift => {
                self.command(key);
            }
            _ => {}
        }
    }

    fn pane_command(&mut self, side: usize, cmd: Cmd) {
        self.active = side;
        let pane = &mut self.panes[side];
        match cmd {
            Cmd::Activate => {}
            Cmd::Deselect => pane.tab_mut().deselect(),
            Cmd::GoTo(text) => {
                let tab = pane.tab_mut();
                if let Some(path) = resolve(&tab.path, &text) {
                    tab.navigate(path, None, &self.tx, &self.ctx);
                }
            }
            Cmd::Drive(root) => pane.tab_mut().navigate(root, None, &self.tx, &self.ctx),
            Cmd::OpenRow(row) => self.open_row(side, row),
            Cmd::SwitchTab(i) => pane.switch(i),
            Cmd::CloseTab(i) => pane.close_tab(i),
            Cmd::NewTab => pane.new_tab(),
            Cmd::Press(key) => self.command(key),
            Cmd::Tool(tool) => self.tool(tool),
            Cmd::MarkAll => pane.tab_mut().mark_all(),
            Cmd::Reload => self.reload_all(),
            Cmd::CopyText(text) => self.ctx.copy_text(text),
            Cmd::OpenWith(path) => self.shell("Öffnen mit", path, open::choose_program),
            Cmd::ShowInExplorer(path) => self.shell("Im Explorer zeigen", path, open::show_in_explorer),
            Cmd::Properties(path) => self.shell("Eigenschaften", path, open::properties),
            Cmd::Drag(row) => self.start_drag(side, row),
            Cmd::Sort(column) => {
                let hidden = self.settings.show_hidden;
                let tab = pane.tab_mut();
                tab.sort.descending = tab.sort.column == column && !tab.sort.descending;
                tab.sort.column = column;
                tab.update_view(hidden);
            }
        }
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Keep | Act::Close => {}
            Act::Zip { sources, base, target } => {
                let target = target.trim().trim_matches('"').to_owned();
                let full = if archive::is_zip_name(std::path::Path::new(&target)) { target } else { target + ".zip" };
                let checked = resolve(&base, &full).ok_or_else(|| "Der Pfad ist ungültig.".to_owned()).and_then(|p| {
                    names::validate(&p.file_name().unwrap_or_default().to_string_lossy())?;
                    Ok(p)
                });
                match checked {
                    Ok(target) => self.start(Task::Zip { sources, target }),
                    Err(e) => self.waiting.push_back(Dialog::Message {
                        title: "ZIP-Name ungültig".into(),
                        text: format!("{full}\n\n{e}"),
                    }),
                }
            }
            Act::Connect(path) => {
                let id = self.panes[self.active].tab().id;
                self.in_background(move || {
                    Some(match network::connect(&path) {
                        Ok(path) => Msg::Connected(id, path),
                        Err(text) => Msg::Failed {
                            title: "Netzwerkordner lässt sich nicht öffnen".into(),
                            text: format!("{}\n\n{text}", path.display()),
                        },
                    })
                });
            }
            Act::RenameMany(jobs) => self.start(Task::Rename(jobs)),
            Act::Sync(rows) => self.start(Task::Sync(rows)),
            Act::GoTo(dir, name) => {
                self.panes[self.active]
                    .tab_mut()
                    .navigate(dir, Some(name), &self.tx, &self.ctx);
            }
            Act::Transfer { dest, base, archive: Some(extract), .. } => match resolve(&base, &dest) {
                Some(dest) => self.start(Task::Extract(Extract { dest, ..extract })),
                None => self.waiting.push_back(Dialog::Message {
                    title: "Ziel ungültig".into(),
                    text: dest,
                }),
            },
            Act::Transfer { kind, sources, dest, base, archive: None } => match resolve(&base, &dest) {                Some(dest_dir) => self.start(Task::Transfer(Request {
                    kind,
                    sources,
                    dest_dir,
                    always_copy: false,
                })),
                None => self.waiting.push_back(Dialog::Message {
                    title: "Ziel ungültig".into(),
                    text: dest,
                }),
            },
            Act::NewFolder(parent, name) => self.in_background(move || {
                Some(match names::create_folder(&parent, &name) {
                    Ok(path) => Msg::Named(path),
                    Err(text) => Msg::Failed {
                        title: format!("„{name}“ ließ sich nicht anlegen"),
                        text,
                    },
                })
            }),
            Act::Rename(path, name) => {
                self.release_watches(std::slice::from_ref(&path));
                self.in_background(move || {
                    Some(match names::rename(&path, &name) {
                        Ok(path) => Msg::Named(path),
                        Err(text) => Msg::Failed {
                            title: "Umbenennen hat nicht geklappt".into(),
                            text: format!("{}\n\n{text}", path.display()),
                        },
                    })
                });
            }
            Act::Recycle(paths) => self.start(Task::Recycle(paths)),
            Act::DeleteForever(paths) => self.start(Task::DeleteForever(paths)),
            Act::OpenFavorite(path) => {
                self.panes[self.active]
                    .tab_mut()
                    .navigate(path, None, &self.tx, &self.ctx);
            }
            Act::SaveSettings { editor } => self.settings.editor = editor.trim().to_owned(),
            Act::Quit => {
                self.quitting = true;
                self.running.iter_mut().for_each(Self::cancel_job);
            }
        }
    }

    // ---- Zeichnen ----

    fn show_dialogs(&mut self) {
        if self.dialog.is_none() && !self.conflict_open() {
            if let Some(next) = self.waiting.pop_front() {
                self.open_dialog(next);
            }
        }
        let pal = self.pal();
        let ctx = self.ctx.clone();
        if let Some(mut dialog) = self.dialog.take() {
            let before = (self.settings.dark, self.settings.show_hidden);
            let fresh = std::mem::take(&mut self.dialog_fresh);
            let file = self
                .settings_path
                .as_ref()
                .map_or_else(|| "(nicht verfügbar)".to_owned(), |p| p.display().to_string());
            let mut shared = dialogs::Shared {
                pal,
                fresh,
                favorites: &mut self.settings.favorites,
                current: &self.panes[self.active].tab().path,
                dark: &mut self.settings.dark,
                show_hidden: &mut self.settings.show_hidden,
                settings_file: &file,
            };
            let act = dialogs::show(&ctx, &mut dialog, &mut shared);
            if before.0 != self.settings.dark {
                theme::apply(&ctx, self.settings.dark);
            }
            if before.1 != self.settings.show_hidden {
                self.refresh_views();
            }
            match act {
                Act::Keep => self.dialog = Some(dialog),
                act => {
                    match dialog {
                        Dialog::Search(mut s) => {
                            s.stop();
                            self.search = Some(s);
                        }
                        Dialog::Sync(mut s) => s.stop(),
                        _ => {}
                    }
                    self.act(act);
                    ctx.request_repaint();
                }
            }
        } else if let Some(r) = self.running.iter_mut().find(|r| r.conflict.is_some()) {
            let fresh = std::mem::take(&mut r.fresh);
            if let Some(c) = &r.conflict {
                if let Some(answer) = dialogs::conflict(&ctx, c, &mut r.for_all, fresh, pal) {
                    r.conflict = None;
                    if answer.is_none() {
                        r.job.control.cancel();
                    }
                    let _ = r.job.answers.send(answer);
                }
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let mut chosen = None;
            ui.menu_button("Werkzeuge", |ui| {
                ui.set_min_width(230.0);
                for (tool, label, key) in pane_view::TOOLS {
                    if ui.add(Button::new(label).shortcut_text(key)).clicked() {
                        chosen = Some(tool);
                    }
                }
            });
            if let Some(tool) = chosen {
                self.tool(tool);
            }
            if ui.button("Favoriten").on_hover_text("Strg+D").clicked() {
                self.open_dialog(Dialog::Favorites { cursor: 0 });
            }
            let label = if self.settings.show_hidden { "Versteckte ausblenden" } else { "Versteckte zeigen" };
            if ui.button(label).on_hover_text("Strg+H").clicked() {
                self.toggle_hidden();
            }
            let label = if self.settings.dark { "Helles Design" } else { "Dunkles Design" };
            if ui.button(label).clicked() {
                self.settings.dark = !self.settings.dark;
                theme::apply(&self.ctx, self.settings.dark);
            }
            if ui.button("Einstellungen").clicked() {
                self.open_dialog(Dialog::Settings {
                    editor: self.settings.editor.clone(),
                });
            }
            if ui.button("Hilfe").on_hover_text("F1").clicked() {
                self.open_dialog(Dialog::Help);
            }
        });
    }

    fn function_bar(&mut self, ui: &mut Ui) {
        const KEYS: [(Key, &str, &str); 7] = [
            (Key::F2, "F2", "Umbenennen"),
            (Key::F3, "F3", "Ansehen"),
            (Key::F4, "F4", "Bearbeiten"),
            (Key::F5, "F5", "Kopieren"),
            (Key::F6, "F6", "Verschieben"),
            (Key::F7, "F7", "Neuer Ordner"),
            (Key::F8, "F8", "Papierkorb"),
        ];
        let pal = self.pal();
        let gap = 5.0;
        let width = (ui.available_width() - gap * (KEYS.len() - 1) as f32) / KEYS.len() as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (key, short, label) in KEYS {
                let mut job = egui::text::LayoutJob::default();
                let font = egui::FontId::proportional(13.0);
                job.append(short, 0.0, egui::TextFormat::simple(font.clone(), pal.accent));
                job.append(label, 6.0, egui::TextFormat::simple(font, pal.text));
                if ui.add_sized([width, 28.0], Button::new(job).truncate()).clicked() {
                    self.command(key);
                }
            }
        });
    }

    fn job_rows(&mut self, ui: &mut Ui) {
        let pal = self.pal();
        for r in &mut self.running {
            let c = &r.job.control;
            let (done, total) = (c.bytes_done.load(Relaxed), c.bytes_total.load(Relaxed));
            let (items, all) = (c.items_done.load(Relaxed), c.items_total.load(Relaxed));
            let (phase, path) = c.state();
            let now = Instant::now();
            r.samples.push_back((now, done));
            while r.samples.len() > 2 && now - r.samples[0].0 > Duration::from_secs(4) {
                r.samples.pop_front();
            }
            let (t0, b0) = r.samples[0];
            let seconds = (now - t0).as_secs_f64();
            let speed = if seconds > 0.4 { done.saturating_sub(b0) as f64 / seconds } else { 0.0 };

            let mut info = String::new();
            if total > 0 && phase != Phase::Counting {
                info = format!("{} von {}", format::size(done.min(total)), format::size(total));
                if speed >= 1.0 && phase == Phase::Working {
                    let rest = total.saturating_sub(done) as f64 / speed;
                    info += &format!("  ·  {}/s  ·  noch {}", format::size(speed as u64), format::duration(rest.ceil() as u64));
                }
            } else if items > 0 {
                info = format!("{} erledigt", format::number(items));
            }
            let what = if r.conflict.is_some() {
                "Wartet auf deine Antwort"
            } else if c.is_cancelled() {
                "Wird abgebrochen"
            } else {
                match phase {
                    Phase::Counting => "Dateien werden gezählt",
                    Phase::Working => r.job.title,
                    Phase::Verifying => "Kopie wird geprüft",
                    Phase::RemovingSource => "Original wird gelöscht",
                }
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(what).strong());
                ui.label(info);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!c.is_cancelled(), Button::new("Abbrechen")).clicked() {
                        c.cancel();
                    }
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    ui.add(egui::Label::new(RichText::new(name).color(pal.dim)).truncate());
                });
            });
            let fraction = if total > 0 {
                (done as f32 / total as f32).min(1.0)
            } else if all > 0 {
                items as f32 / all as f32
            } else {
                0.0
            };
            ui.add(ProgressBar::new(fraction).fill(pal.accent).desired_height(7.0));
            ui.add_space(3.0);
        }
        for r in &mut self.running {
            if r.job.control.is_cancelled() && r.conflict.is_some() {
                Self::cancel_job(r);
            }
        }
    }

    fn show_panes(&mut self, ui: &mut Ui) {
        const GRIP: f32 = middle::WIDTH;
        let pal = self.pal();
        let full = ui.available_rect_before_wrap();
        let usable = (full.width() - GRIP).max(1.0);
        // Keine Seite schmaler als 280 Punkte.
        let min = (280.0 / usable).min(0.5);
        self.settings.split = self.settings.split.clamp(min, 1.0 - min);
        let x = full.min.x + usable * self.settings.split;
        let grip = Rect::from_min_max(egui::pos2(x, full.min.y), egui::pos2(x + GRIP, full.max.y));
        let r = ui
            .interact(grip, ui.scope_id().with("trennlinie"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal)
            .on_hover_text("Ziehen verschiebt, Doppelklick teilt gleich auf");
        if r.dragged() {
            self.settings.split += r.drag_delta().x / usable;
        }
        if r.double_clicked() {
            self.settings.split = 0.5;
        }
        let color = if r.hovered() || r.dragged() { pal.accent } else { pal.line };
        ui.painter().rect_filled(Rect::from_center_size(grip.center(), vec2(2.0, 30.0)), 1.0, color);
        let chosen = middle::show(ui, grip, self.preview.is_some(), pal);

        let places = self.places.lock().map(|d| d.clone()).unwrap_or_default();
        let areas = [
            Rect::from_min_max(full.min, egui::pos2(x, full.max.y)),
            Rect::from_min_max(egui::pos2(x + GRIP, full.min.y), full.max),
        ];
        let mut cmds = Vec::new();
        if let Some(preview) = &mut self.preview {
            let tab = self.panes[self.active].tab();
            let target = tab.current().map(|e| Target {
                path: tab.path.join(&e.name),
                is_dir: e.is_dir,
                size: e.size,
                modified: e.modified,
            });
            preview.follow(target, &self.tx, &self.ctx);
        }
        for (side, area) in areas.into_iter().enumerate() {
            // Verdeckt die Vorschau eine Seite, lässt sich dort nichts ablegen.
            self.panes[side].tab_mut().area = Rect::NOTHING;
            let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("seite", side)));
            child.set_clip_rect(area.expand(1.0).intersect(ui.clip_rect()));
            if let Some(preview) = self.preview.as_mut().filter(|_| side != self.active) {
                if preview.show(&mut child, pal) {
                    self.preview = None;
                }
                continue;
            }
            let list = pane_view::show(&mut child, side, &mut self.panes[side], side == self.active, &places, &mut self.thumbs, pal);
            cmds.extend(list.into_iter().map(|c| (side, c)));
        }
        self.thumbs.end_frame(&self.ctx);
        for (side, cmd) in cmds {
            self.pane_command(side, cmd);
        }
        match chosen {
            Some(middle::Action::Unpack) => self.tool(Tool::Unpack),
            Some(middle::Action::Pack) => self.tool(Tool::Pack),
            Some(middle::Action::Preview) => self.tool(Tool::Preview),
            Some(middle::Action::Recycle) => self.command(Key::F8),
            None => {}
        }
        self.show_drag(pal);
    }

    // ---- Speichern und Beenden ----

    fn collect_settings(&mut self) {
        self.settings.active_side = self.active;
        self.settings.left = self.panes[0].state();
        self.settings.right = self.panes[1].state();
        let (size, maximized, minimized) = self.ctx.input(|i| {
            let v = i.viewport();
            (
                v.inner_rect.map(|r| r.size()),
                v.maximized.unwrap_or(false),
                v.minimized.unwrap_or(false),
            )
        });
        if !minimized {
            self.settings.maximized = maximized;
            if let Some(size) = size.filter(|s| !maximized && s.x > 100.0 && s.y > 100.0) {
                self.settings.window = [size.x.round(), size.y.round()];
            }
        }
    }

    fn save_settings(&mut self) {
        self.collect_settings();
        let Some(path) = self.settings_path.as_ref().filter(|_| self.settings != self.saved) else {
            return;
        };
        match settings::save(path, &self.settings) {
            Ok(()) => self.saved = self.settings.clone(),
            Err(e) if !self.save_failed => {
                self.save_failed = true;
                self.waiting.push_back(Dialog::Problems {
                    title: "Einstellungen".into(),
                    intro: "Die Einstellungen ließen sich nicht speichern:".into(),
                    list: vec![Problem::io(path, &e)],
                });
            }
            Err(_) => {}
        }
    }

    fn check_close(&mut self) {
        if self.quitting {
            if self.running.is_empty() {
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        } else if !self.running.is_empty() && self.ctx.input(|i| i.viewport().close_requested()) {
            self.ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.open_dialog(Dialog::Quit);
        }
        // Während des Abbrechens nicht hart schließen, sonst bleiben Reste.
        if self.quitting && !self.running.is_empty() && self.ctx.input(|i| i.viewport().close_requested()) {
            self.ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }
}

impl eframe::App for App {
    /// Nimmt egui die Tasten ab, solange die Dateiliste bedient wird. Sonst
    /// würde Tab durch Schaltflächen springen und Enter sie auslösen.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(debug_assertions)]
        if let Some(script) = &mut self.script {
            script.feed(ctx, raw);
        }
        self.filter_input(ctx, raw);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings();
    }
}

impl App {
    fn filter_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let to_list = self.dialog.is_none()
            && self.waiting.is_empty()
            && !self.conflict_open()
            && !ctx.text_edit_focused()
            && !egui::Popup::is_any_open(ctx);
        let (inputs, modifiers) = (&mut self.inputs, &mut self.modifiers);
        raw.events.retain(|event| {
            match event {
                Event::ModifiersChanged(m) => *modifiers = *m,
                Event::Key { modifiers: m, .. } => *modifiers = *m,
                _ => {}
            }
            if !to_list {
                return true;
            }
            match event {
                Event::Key { key, pressed: true, modifiers, .. } => {
                    inputs.push(Input::Key(*key, *modifiers));
                    false
                }
                Event::Text(text) => {
                    inputs.push(Input::Text(text.clone()));
                    false
                }
                // egui macht aus Umschalt+Entf ein „Ausschneiden“.
                Event::Cut if modifiers.shift && !modifiers.ctrl => {
                    inputs.push(Input::Key(Key::Delete, *modifiers));
                    false
                }
                Event::Cut | Event::Copy | Event::Paste(_) => false,
                _ => true,
            }
        });
    }

    fn draw(&mut self, ui: &mut Ui) {
        #[cfg(debug_assertions)]
        if self.script.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(30));
        }
        self.receive();
        self.poll_jobs();
        self.handle_inputs();

        // Manche Netzlaufwerke melden Änderungen nicht. Darum beim
        // Zurückkehren ins Fenster immer nachsehen.
        let focus = ui.input(|i| i.focused);
        if focus && !self.had_focus {
            self.reload_all();
        }
        self.had_focus = focus;
        for pane in &mut self.panes {
            pane.tab_mut().poll(&self.tx, &self.ctx);
        }

        let pal = self.pal();
        let bar = |x: i8, y: i8| Frame::new().fill(pal.bg).inner_margin(egui::Margin::symmetric(x, y));
        // Unabhängig von der Vergrößerung in egui, damit Windows die Knöpfe dort findet.
        let height = duo_core::title_bar::HEIGHT / self.ctx.zoom_factor();
        Panel::top("titel").exact_size(height).frame(bar(0, 0)).show_separator_line(false).show(ui, |ui| {
            title::show(ui, ui.max_rect(), &self.icon, pal);
        });
        Panel::top("oben").frame(bar(10, 6)).show(ui, |ui| self.toolbar(ui));
        Panel::bottom("tasten").frame(bar(8, 7)).show(ui, |ui| self.function_bar(ui));
        if !self.running.is_empty() {
            Panel::bottom("auftraege").frame(bar(10, 5)).show(ui, |ui| self.job_rows(ui));
        }
        CentralPanel::default().frame(bar(8, 2)).show(ui, |ui| self.show_panes(ui));
        self.show_dialogs();
        self.check_close();

        if Instant::now() >= self.next_save {
            self.next_save = Instant::now() + Duration::from_secs(5);
            self.save_settings();
        }
    }
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod ui_tests;

/// Braucht der Text Schriften, die erst nachgeladen werden müssen?
fn east_asian(doc: &Document) -> bool {
    doc.lines.iter().take(5000).any(|l| theme::needs_east_asian(l))
}

/// Hält die Laufwerksliste aktuell. Läuft bis zum Programmende.
fn watch_places(ctx: egui::Context, shared: Arc<Mutex<Places>>) {
    std::thread::spawn(move || loop {
        let list = Places {
            drives: drives::list(),
            folders: folders::list(),
            clouds: clouds::list(),
        };
        let changed = shared.lock().is_ok_and(|mut old| {
            let changed = *old != list;
            *old = list;
            changed
        });
        if changed {
            ctx.request_repaint();
        }
        std::thread::sleep(Duration::from_secs(5));
    });
}
