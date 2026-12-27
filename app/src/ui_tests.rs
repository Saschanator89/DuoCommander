//! Bedient das ganze Programm mit echten Tastenfolgen, nur ohne Fenster.
//! Alle Dateien liegen in Temp-Ordnern.

use super::*;
use duo_core::settings::{Side, TabState};
use eframe::egui::{pos2, RawInput};
use std::fs;
use std::path::Path;

struct Ui_ {
    ctx: egui::Context,
    app: App,
    dir: tempfile::TempDir,
    time: f64,
    shapes: Vec<egui::epaint::ClippedShape>,
}

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers {
    alt: false,
    ctrl: true,
    shift: false,
    mac_cmd: false,
    command: true,
};

impl Ui_ {
    fn new(left: &[(&str, &str)], right: &[(&str, &str)]) -> Self {
        let dir = tempfile::Builder::new().prefix("duocommander-test-").tempdir().unwrap();
        for (side, files) in [("l", left), ("r", right)] {
            fs::create_dir(dir.path().join(side)).unwrap();
            for (name, text) in files {
                let path = dir.path().join(side).join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
        }
        let side = |n: &str| Side {
            active_tab: 0,
            tabs: vec![TabState { path: dir.path().join(n), sort: Default::default() }],
        };
        let settings = Settings { left: side("l"), right: side("r"), ..Default::default() };
        let ctx = egui::Context::default();
        let app = App::new(&ctx, settings, Some(dir.path().join("cfg/settings.toml")), None);
        let mut ui = Self { ctx, app, dir, time: 0.0, shapes: Vec::new() };
        ui.until("geladen", |a| a.panes.iter().all(|p| p.tab().ready()));
        ui
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.02;
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 780.0))),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        self.app.filter_input(&self.ctx, &mut raw);
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.draw(ui));
        out.textures_delta.clear();
        self.shapes = out.shapes;
    }

    fn until(&mut self, what: &str, ok: impl Fn(&App) -> bool) {
        for _ in 0..1500 {
            self.frame(vec![]);
            if ok(&self.app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        let list = |n: &str| -> Vec<_> {
            fs::read_dir(self.path(n)).unwrap().map(|e| e.unwrap().file_name()).collect()
        };
        panic!("nicht eingetreten: {what}; links {:?}, rechts {:?}", list("l"), list("r"));
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![
                Event::ModifiersChanged(modifiers),
                Event::Key { key, physical_key: None, pressed, repeat: false, modifiers },
            ]);
        }
        self.frame(vec![Event::ModifiersChanged(NONE)]);
    }

    fn keys(&mut self, keys: &[Key]) {
        for k in keys {
            self.key(*k, NONE);
        }
    }

    fn text(&mut self, text: &str) {
        for c in text.chars() {
            self.frame(vec![Event::Text(c.to_string())]);
        }
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.click_with(pos, egui::PointerButton::Primary);
    }

    /// Mitte eines Texts, der gerade auf dem Bildschirm steht.
    fn find(&self, text: &str) -> Option<egui::Pos2> {
        self.shapes.iter().rev().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() / 2.0),
            _ => None,
        })
    }

    fn right_click(&mut self, text: &str) {
        let pos = self.find(text).unwrap_or_else(|| panic!("{text} nicht sichtbar"));
        self.click_with(pos, egui::PointerButton::Secondary);
        self.frame(vec![]);
        self.frame(vec![]);
    }

    fn choose(&mut self, text: &str) {
        let pos = self.find(text).unwrap_or_else(|| panic!("{text} nicht im Menü"));
        self.click(pos);
        self.frame(vec![]);
    }

    fn click_with(&mut self, pos: egui::Pos2, button: egui::PointerButton) {
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: NONE,
            }]);
        }
    }

    /// Umschalt+Entf kommt von winit als „Ausschneiden“ an.
    fn shift_delete(&mut self) {
        self.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::Cut]);
        self.frame(vec![Event::ModifiersChanged(NONE)]);
    }

    fn idle(&mut self) {
        self.until("Auftrag fertig", |a| a.running.is_empty() && a.panes.iter().all(|p| p.tab().ready()));
    }

    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }

    fn read(&self, p: &str) -> String {
        fs::read_to_string(self.path(p)).unwrap()
    }

    fn cursor_name(&self) -> String {
        let t = self.app.panes[self.app.active].tab();
        t.entry(t.cursor).map_or("..".into(), |e| e.display_name())
    }

    fn here(&self) -> &Path {
        &self.app.panes[self.app.active].tab().path
    }
}

#[test]
fn navigation_and_tabs() {
    let mut u = Ui_::new(&[("sub/x", ""), ("z", "")], &[]);
    u.key(Key::Tab, NONE);
    assert_eq!(u.app.active, 1);
    u.key(Key::Tab, NONE);
    assert_eq!(u.app.active, 0);
    u.keys(&[Key::ArrowDown, Key::Enter]);
    u.until("Ordner offen", |a| a.panes[0].tab().path.ends_with("sub"));
    u.key(Key::Backspace, NONE);
    u.until("zurück", |a| a.panes[0].tab().path.ends_with("l"));
    assert_eq!(u.cursor_name(), "sub");
    u.key(Key::End, NONE);
    assert_eq!(u.cursor_name(), "z");
    u.key(Key::T, CTRL);
    assert_eq!((u.app.panes[0].tabs.len(), u.app.panes[0].active), (2, 1));
    u.key(Key::Tab, CTRL);
    assert_eq!(u.app.panes[0].active, 0);
    u.key(Key::W, CTRL);
    u.key(Key::W, CTRL);
    assert_eq!(u.app.panes[0].tabs.len(), 1);
}

#[test]
fn copy_then_skip_then_overwrite() {
    let mut u = Ui_::new(&[("a.txt", "neu")], &[]);
    let start = |u: &mut Ui_| {
        u.key(Key::End, NONE);
        u.key(Key::F5, NONE);
        assert!(matches!(u.app.dialog, Some(Dialog::Transfer { .. })));
        u.key(Key::Enter, NONE);
    };
    start(&mut u);
    u.idle();
    assert_eq!(u.read("r/a.txt"), "neu");

    fs::write(u.path("l/a.txt"), "neuer").unwrap();
    start(&mut u);
    u.until("Konflikt", |a| a.conflict_open());
    u.frame(vec![]);
    // Fokus liegt auf „Überspringen“.
    u.key(Key::Enter, NONE);
    u.idle();
    assert_eq!(u.read("r/a.txt"), "neu");

    start(&mut u);
    u.until("Konflikt", |a| a.conflict_open());
    u.frame(vec![]);
    u.keys(&[Key::Tab, Key::Tab, Key::Tab, Key::Enter]);
    u.idle();
    assert_eq!(u.read("r/a.txt"), "neuer");
    assert!(u.app.dialog.is_none());
}

#[test]
fn escape_in_conflict_cancels() {
    let mut u = Ui_::new(&[("a", "neu")], &[("a", "alt")]);
    u.keys(&[Key::End, Key::F6, Key::Enter]);
    u.until("Konflikt", |a| a.conflict_open());
    u.key(Key::Escape, NONE);
    u.idle();
    assert_eq!((u.read("l/a"), u.read("r/a")), ("neu".into(), "alt".into()));
}

#[test]
fn move_marked_files() {
    let mut u = Ui_::new(&[("a", ""), ("b", ""), ("c", "")], &[]);
    u.keys(&[Key::ArrowDown, Key::Insert]);
    u.text(" ");
    assert_eq!(u.app.panes[0].tab().targets().len(), 2);
    u.keys(&[Key::F6, Key::Enter]);
    u.idle();
    assert!(u.path("r/a").exists() && u.path("r/b").exists() && !u.path("l/a").exists());
    assert!(u.path("l/c").exists());
}

#[test]
fn new_folder_and_rename() {
    let mut u = Ui_::new(&[("bericht.txt", "")], &[]);
    u.key(Key::F7, NONE);
    u.text("Käse:");
    u.key(Key::Enter, NONE);
    assert!(u.app.dialog.is_some(), "ungültiger Name darf nicht durchgehen");
    u.key(Key::Backspace, NONE);
    u.key(Key::Enter, NONE);
    u.until("ausgewählt", |a| {
        let t = a.panes[0].tab();
        t.entry(t.cursor).is_some_and(|e| e.display_name() == "Käse")
    });
    assert!(u.path("l/Käse").is_dir());

    u.keys(&[Key::End, Key::F2]);
    // Nur der Name ist vorausgewählt, die Endung bleibt.
    u.text("neu");
    u.key(Key::Enter, NONE);
    u.until("umbenannt", |a| a.dialog.is_none());
    let target = u.path("l/neu.txt");
    u.until("umbenannt", |_| target.exists());
}

#[test]
fn rename_folder_that_the_other_side_shows() {
    let mut u = Ui_::new(&[("alt/tief/x", "")], &[]);
    let deep = u.path("l/alt/tief");
    let (tx, ctx) = (u.app.tx.clone(), u.ctx.clone());
    u.app.panes[1].tab_mut().navigate(deep.clone(), None, &tx, &ctx);
    u.until("rechts offen", |a| a.panes[1].tab().path == deep);
    u.keys(&[Key::End, Key::F2]);
    u.text("neu");
    u.key(Key::Enter, NONE);
    let target = u.path("l/neu");
    u.until("umbenannt", |a| target.exists() || a.dialog.is_some());
    assert!(target.exists(), "Überwachung blockiert das Umbenennen");
    // Die rechte Seite weicht auf den nächsten vorhandenen Ordner aus.
    let parent = u.path("l");
    u.until("ausgewichen", |a| a.panes[1].tab().path == parent);
}

#[test]
fn filter_typing() {
    let mut u = Ui_::new(&[("mein haus", ""), ("mein hof", ""), ("rest", "")], &[]);
    u.text("mein ho");
    assert_eq!(u.app.panes[0].tab().filter, "mein ho");
    assert_eq!(u.cursor_name(), "mein hof");
    u.key(Key::Backspace, NONE);
    assert_eq!(u.app.panes[0].tab().view.len(), 2);
    u.key(Key::Escape, NONE);
    assert_eq!(u.app.panes[0].tab().view.len(), 3);
    assert!(u.here().ends_with("l"));
}

#[test]
fn delete_forever_needs_a_deliberate_choice() {
    let mut u = Ui_::new(&[("a", "1")], &[]);
    u.key(Key::End, NONE);
    u.shift_delete();
    assert!(matches!(u.app.dialog, Some(Dialog::DeleteForever { .. })));
    // Enter trifft „Abbrechen“.
    u.key(Key::Enter, NONE);
    u.idle();
    assert!(u.path("l/a").exists() && u.app.dialog.is_none());

    // Strg+X darf nichts löschen.
    u.frame(vec![Event::ModifiersChanged(CTRL), Event::Cut]);
    u.frame(vec![Event::ModifiersChanged(NONE)]);
    assert!(u.app.dialog.is_none());

    u.shift_delete();
    u.keys(&[Key::Tab, Key::Enter]);
    u.idle();
    assert!(!u.path("l/a").exists());
}

#[test]
fn delete_on_parent_row_does_nothing() {
    let mut u = Ui_::new(&[("a", "1")], &[]);
    u.keys(&[Key::Home, Key::Delete]);
    assert!(matches!(u.app.dialog, Some(Dialog::Message { .. })));
    u.key(Key::Enter, NONE);
    assert!(u.app.dialog.is_none() && u.path("l/a").exists());
}

#[test]
fn favorites_and_saved_settings() {
    let mut u = Ui_::new(&[("sub/x", "")], &[]);
    u.key(Key::D, CTRL);
    u.text("+");
    assert_eq!(u.app.settings.favorites, [u.path("l")]);
    u.key(Key::Escape, NONE);
    u.keys(&[Key::End, Key::Enter]);
    u.until("Ordner offen", |a| a.panes[0].tab().path.ends_with("sub"));
    u.key(Key::D, CTRL);
    u.key(Key::Enter, NONE);
    u.until("Favorit offen", |a| a.panes[0].tab().path.ends_with("l"));
    u.app.save_settings();
    let (saved, note) = settings::load(&u.path("cfg/settings.toml"));
    assert!(note.is_none());
    assert_eq!(saved.favorites, [u.path("l")]);
    assert_eq!(saved.left.tabs[0].path, u.path("l"));
}

#[test]
fn path_line_opens_folder_and_reports_missing() {
    let mut u = Ui_::new(&[("sub/x", "")], &[]);
    for (text, ok) in [("sub", true), ("gibt es nicht", false)] {
        u.key(Key::L, CTRL);
        u.frame(vec![]);
        assert!(u.ctx.text_edit_focused());
        u.key(Key::A, CTRL);
        u.text(text);
        u.key(Key::Enter, NONE);
        if ok {
            u.until("offen", |a| a.panes[0].tab().path.ends_with("sub"));
        } else {
            u.until("Meldung", |a| matches!(a.dialog, Some(Dialog::Message { .. })));
            assert!(u.here().ends_with("sub"));
        }
    }
}

#[test]
fn list_updates_by_itself() {
    let mut u = Ui_::new(&[("a", "")], &[]);
    fs::write(u.path("r/neu"), "").unwrap();
    u.until("neu sichtbar", |a| a.panes[1].tab().view.len() == 1);
    fs::remove_file(u.path("l/a")).unwrap();
    u.until("weg", |a| a.panes[0].tab().view.is_empty());
}

#[test]
fn viewer_opens_and_closes() {
    let mut u = Ui_::new(&[("a.txt", "Größe")], &[]);
    u.keys(&[Key::End, Key::F3]);
    u.until("Text da", |a| {
        matches!(&a.dialog, Some(Dialog::Viewer(v)) if matches!(&v.doc, Some(Ok(d)) if d.lines == ["Größe"]))
    });
    u.key(Key::Escape, NONE);
    assert!(u.app.dialog.is_none());
}

#[test]
fn click_selects_row_and_side() {
    let mut u = Ui_::new(&[], &[("a", ""), ("b", "")]);
    // Zweite Seite, irgendwo in der Liste: die Seite wird aktiv.
    u.click(pos2(900.0, 500.0));
    assert_eq!(u.app.active, 1);
}

#[test]
fn right_click_menu_acts_on_the_clicked_entry() {
    let mut u = Ui_::new(&[("aaa", ""), ("bbb", ""), ("ccc", "")], &[]);
    // „aaa“ ist markiert, geklickt wird „ccc“: nur „ccc“ zählt.
    u.keys(&[Key::ArrowDown, Key::Insert]);
    u.right_click("ccc");
    assert_eq!(u.app.panes[0].tab().targets(), [u.path("l/ccc")]);
    assert!(u.find("Öffnen mit …").is_some());
    u.choose("In den Papierkorb");
    assert!(matches!(&u.app.dialog, Some(Dialog::Recycle { paths }) if *paths == [u.path("l/ccc")]));
    u.key(Key::Escape, NONE);
    assert!(u.app.dialog.is_none() && u.find("Öffnen mit …").is_none());
    assert!(u.path("l/ccc").exists());

    u.right_click("bbb");
    u.choose("Umbenennen");
    assert!(matches!(u.app.dialog, Some(Dialog::Rename { .. })));
}

#[test]
fn right_click_inside_the_marking_keeps_it() {
    let mut u = Ui_::new(&[("aaa", ""), ("bbb", ""), ("ccc", "")], &[]);
    u.keys(&[Key::ArrowDown, Key::Insert, Key::Insert]);
    u.right_click("aaa");
    assert_eq!(u.app.panes[0].tab().targets().len(), 2);
    u.choose("Kopieren zur anderen Seite");
    u.key(Key::Enter, NONE);
    u.idle();
    assert!(u.path("r/aaa").exists() && u.path("r/bbb").exists() && !u.path("r/ccc").exists());
}

#[test]
fn right_click_on_empty_area_and_escape() {
    let mut u = Ui_::new(&[("aaa", "")], &[("rrr", "")]);
    u.click_with(pos2(900.0, 500.0), egui::PointerButton::Secondary);
    u.frame(vec![]);
    u.frame(vec![]);
    assert_eq!(u.app.active, 1);
    assert!(u.find("Neuer Ordner").is_some());
    // Tasten gehen an das Menü, nicht an die Liste.
    u.key(Key::Escape, NONE);
    u.frame(vec![]);
    assert!(u.find("Alles markieren").is_none());
    u.click_with(pos2(900.0, 500.0), egui::PointerButton::Secondary);
    u.frame(vec![]);
    u.frame(vec![]);
    u.choose("Alles markieren");
    assert_eq!(u.app.panes[1].tab().targets(), [u.path("r/rrr")]);
}
const ALT: Modifiers = Modifiers { alt: true, ctrl: false, shift: false, mac_cmd: false, command: false };

fn marked_two(u: &mut Ui_) {
    u.keys(&[Key::ArrowDown, Key::Insert, Key::Insert]);
}

#[test]
fn multi_rename_with_counter_and_blocking() {
    let mut u = Ui_::new(&[("a.txt", "A"), ("b.txt", "B"), ("bild 3.txt", "C")], &[]);
    marked_two(&mut u);
    u.key(Key::F2, NONE);
    let Some(Dialog::MultiRename(m)) = &mut u.app.dialog else { panic!("kein Fenster") };
    // Führt zum Namen, den die dritte Datei schon hat: gesperrt.
    m.rules.template = "bild {nr}".into();
    m.rules.digits = 1;
    m.rules.start = 2;
    u.frame(vec![]);
    u.choose("Umbenennen");
    let Some(Dialog::MultiRename(m)) = &mut u.app.dialog else { panic!("Fehler wurde nicht blockiert") };
    assert_eq!(m.rows.as_ref().unwrap().iter().filter(|r| r.error.is_some()).count(), 1);
    m.rules.start = 1;
    u.frame(vec![]);
    u.frame(vec![]);
    u.choose("Umbenennen");
    u.idle();
    assert_eq!((u.read("l/bild 1.txt"), u.read("l/bild 2.txt")), ("A".into(), "B".into()));
    assert_eq!(u.read("l/bild 3.txt"), "C");
    assert!(!u.path("l/a.txt").exists() && u.app.dialog.is_none());
}

#[test]
fn zip_create_browse_extract() {
    let mut u = Ui_::new(&[("ordner/tief/x.txt", "innen"), ("y.txt", "Y")], &[]);
    marked_two(&mut u);
    u.key(Key::F5, ALT);
    assert!(matches!(&u.app.dialog, Some(Dialog::Zip { target, .. }) if target.ends_with(r"r\l.zip")));
    u.key(Key::Enter, NONE);
    u.idle();
    assert!(u.path("r/l.zip").is_file());

    // Rechts ins ZIP hinein, Ordner öffnen, eine Datei nach links entpacken.
    u.key(Key::Tab, NONE);
    u.keys(&[Key::End, Key::Enter]);
    u.until("ZIP offen", |a| a.panes[1].tab().archive.is_some() && a.panes[1].tab().ready());
    assert_eq!(u.app.panes[1].tab().view.len(), 2);
    u.key(Key::ArrowDown, NONE);
    assert_eq!(u.cursor_name(), "ordner");
    u.key(Key::Enter, NONE);
    u.until("Ordner im ZIP", |a| a.panes[1].tab().path.ends_with("ordner"));
    u.keys(&[Key::End]);
    assert_eq!(u.cursor_name(), "tief");
    u.key(Key::F5, NONE);
    u.key(Key::Enter, NONE);
    u.idle();
    assert_eq!(u.read("l/tief/x.txt"), "innen");

    // Im ZIP ist Ändern gesperrt.
    let before = fs::read(u.path("r/l.zip")).unwrap();
    for key in [Key::F2, Key::F4, Key::F6, Key::F7, Key::F8] {
        u.key(key, NONE);
        assert!(matches!(&u.app.dialog, Some(Dialog::Message { title, .. }) if title.contains("nur lesbar")));
        u.key(Key::Escape, NONE);
    }
    u.shift_delete();
    assert!(matches!(u.app.dialog, Some(Dialog::Message { .. })));
    u.key(Key::Escape, NONE);
    assert_eq!(fs::read(u.path("r/l.zip")).unwrap(), before);

    // Wieder hinaus: Der Cursor steht auf dem ZIP.
    u.key(Key::Backspace, NONE);
    u.until("oben im ZIP", |a| a.panes[1].tab().path.ends_with("l.zip"));
    u.key(Key::Backspace, NONE);
    u.until("draußen", |a| a.panes[1].tab().archive.is_none());
    assert_eq!(u.cursor_name(), "l.zip");

    u.key(Key::F9, ALT);
    u.key(Key::Enter, NONE);
    u.idle();
    assert_eq!(u.read("l/l/y.txt"), "Y");

    // Dasselbe über den Knopf in der Mitte.
    let press = |u: &mut Ui_, action| {
        let pos = u.ctx.read_response(middle::id(action)).unwrap().rect.center();
        u.click(pos);
        u.frame(vec![]);
    };
    fs::remove_dir_all(u.path("l/l")).unwrap();
    press(&mut u, middle::Action::Unpack);
    assert!(matches!(&u.app.dialog, Some(Dialog::Transfer { archive: Some(_), .. })));
    u.key(Key::Enter, NONE);
    u.idle();
    assert_eq!(u.read("l/l/y.txt"), "Y");

    // Auch das Erstellen geht über einen Knopf.
    press(&mut u, middle::Action::Pack);
    assert!(matches!(&u.app.dialog, Some(Dialog::Zip { .. })));
    u.key(Key::Escape, NONE);

    // Ohne ZIP unter dem Cursor kommt ein Hinweis.
    u.key(Key::Home, NONE);
    press(&mut u, middle::Action::Unpack);
    assert!(matches!(&u.app.dialog, Some(Dialog::Message { .. })));
}

#[test]
fn search_and_jump_to_hit() {
    let mut u = Ui_::new(&[("eins/a.txt", "nichts"), ("zwei/b.txt", "die Nadel")], &[]);
    u.key(Key::F7, ALT);
    u.text("*.txt");
    let Some(Dialog::Search(s)) = &mut u.app.dialog else { panic!("kein Fenster") };
    assert_eq!(s.query.names, "*.txt");
    s.query.text = "nadel".into();
    u.key(Key::Enter, NONE);
    u.until("Suche fertig", |a| matches!(&a.dialog, Some(Dialog::Search(s)) if s.result.is_some()));
    u.key(Key::Enter, NONE);
    u.until("beim Treffer", |a| a.panes[0].tab().path.ends_with("zwei"));
    assert_eq!(u.cursor_name(), "b.txt");
    // Die Treffer sind danach noch da.
    u.key(Key::F7, ALT);
    assert!(matches!(&u.app.dialog, Some(Dialog::Search(s)) if s.hits.len() == 1));
}

#[test]
fn sync_shows_the_list_before_anything_happens() {
    let mut u = Ui_::new(&[("nur links", "L"), ("gleich", "=")], &[("nur rechts", "R"), ("gleich", "=")]);
    u.key(Key::S, CTRL);
    u.key(Key::Enter, NONE);
    u.until("verglichen", |a| matches!(&a.dialog, Some(Dialog::Sync(s)) if s.rows.is_some()));
    u.frame(vec![]);
    assert!(!u.path("r/nur links").exists() && !u.path("l/nur rechts").exists());
    // „nur rechts“ auf „nichts tun“: ← kopieren, Papierkorb, nichts.
    u.choose("←  kopieren");
    u.choose("rechts in Papierkorb");
    u.choose("1 Aktion ausführen");
    u.idle();
    assert_eq!(u.read("r/nur links"), "L");
    assert!(u.path("r/nur rechts").exists() && !u.path("l/nur rechts").exists());
}

#[test]
fn preview_follows_the_cursor() {
    let mut u = Ui_::new(&[("a.txt", "erste"), ("b.txt", "zweite"), ("ordner/x", "")], &[]);
    let line = |a: &App| match a.preview.as_ref().and_then(|p| p.shown.as_ref()) {
        Some(Ok(Preview::Text(d))) => d.lines[0].clone(),
        Some(Ok(Preview::Folder)) => "ordner".into(),
        _ => String::new(),
    };
    u.key(Key::Q, CTRL);
    u.key(Key::ArrowDown, NONE);
    u.until("Ordner", |a| line(a) == "ordner");
    u.key(Key::ArrowDown, NONE);
    u.until("erste Datei", |a| line(a) == "erste");
    u.key(Key::ArrowDown, NONE);
    u.until("zweite Datei", |a| line(a) == "zweite");
    // Änderungen an der Datei erscheinen von selbst.
    fs::write(u.path("l/b.txt"), "geändert").unwrap();
    u.until("neu geladen", |a| line(a) == "geändert");
    u.key(Key::Q, CTRL);
    assert!(u.app.preview.is_none());
}
#[test]
fn narrow_lists_keep_the_names() {
    let mut u = Ui_::new(&[("notiz.txt", "")], &[]);
    let usable = 1280.0 - 16.0 - middle::WIDTH;
    // Breite der linken Seite, sichtbare Spalten: Endung, Datum
    for (width, ext, date) in [(560.0, true, true), (460.0, false, true), (300.0, false, false)] {
        u.app.settings.split = width / usable;
        // Rechts liegt ein leerer Ordner, dort stehen aber dieselben Überschriften.
        u.frame(vec![]);
        u.frame(vec![]);
        let left = |text: &str| {
            u.shapes.iter().any(|s| match &s.shape {
                egui::Shape::Text(t) => t.galley.text() == text && t.pos.x < width,
                _ => false,
            })
        };
        assert_eq!((left("Endung"), left("Datum")), (ext, date), "{width}");
        assert!(left("Name") && left("Größe"));
        assert_eq!((left("notiz"), left("notiz.txt")), (ext, !ext), "{width}");
    }
}

#[test]
fn free_space_below_the_list() {
    let mut u = Ui_::new(&[("a", "")], &[]);
    let root = duo_core::sys::root_of(u.dir.path()).unwrap();
    let drive = duo_core::drives::Drive { letter: 'X', root, label: String::new(), space: Some((1 << 30, 4 << 30)) };
    u.app.places.lock().unwrap().drives = vec![drive];
    u.frame(vec![]);
    let right_end = u.app.panes[1].tab().area.max.x;
    let pos = u.find("75% belegt, 1,00 GB verfügbar").unwrap();
    assert!(pos.x < right_end && pos.x > right_end - 150.0);
    u.text("a");
    u.frame(vec![]);
    assert!(u.find("75% belegt, 1,00 GB verfügbar").is_some());
}

#[test]
fn cloud_and_network_buttons() {
    let mut u = Ui_::new(&[("a", "")], &[]);
    fs::create_dir(u.path("wolke")).unwrap();
    fs::write(u.path("wolke/notiz.txt"), "").unwrap();
    u.app.places.lock().unwrap().clouds =
        vec![duo_core::clouds::Cloud { name: "Testwolke".into(), path: u.path("wolke") }];
    u.frame(vec![]);
    // Der Knopf der rechten Seite wird zuletzt gezeichnet.
    u.choose("Testwolke");
    u.until("Wolke offen", |a| a.panes[1].tab().path.ends_with("wolke") && a.panes[1].tab().ready());
    assert_eq!(u.app.active, 1);

    // Desktop, Downloads und Dokumente führen in ihren Ordner.
    fs::create_dir(u.path("ablage")).unwrap();
    u.app.places.lock().unwrap().folders = vec![duo_core::folders::Folder { name: "Downloads", path: u.path("ablage") }];
    u.frame(vec![]);
    u.choose("Downloads");
    u.until("Ordner offen", |a| a.panes[1].tab().path.ends_with("ablage") && a.panes[1].tab().ready());

    // Ohne echte Netzwerksuche: Fenster schon mit Ergebnissen öffnen.
    let share = u.path("frei").display().to_string();
    fs::create_dir(&share).unwrap();
    let (server, name) = share.rsplit_once('\\').unwrap();
    u.app.dialog = Some(Dialog::Network(Box::new(tools::Network {
        open: Some((server.into(), Some(Ok(vec![name.into()])))),
        ..Default::default()
    })));
    u.frame(vec![]);
    u.frame(vec![]);
    u.choose("frei");
    u.until("Freigabe offen", |a| a.panes[1].tab().path.ends_with("frei"));
    assert!(u.app.dialog.is_none());
}
impl Ui_ {
    fn grab(&mut self, text: &str, modifiers: Modifiers) {
        self.frame(vec![Event::ModifiersChanged(modifiers)]);
        let pos = self.find(text).unwrap_or_else(|| panic!("{text} nicht sichtbar"));
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, true, modifiers);
        self.frame(vec![Event::PointerMoved(pos + vec2(15.0, 0.0))]);
        self.frame(vec![Event::PointerMoved(pos + vec2(30.0, 5.0))]);
        assert!(self.app.drag.is_some());
    }

    fn button(&mut self, pos: egui::Pos2, pressed: bool, modifiers: Modifiers) {
        self.frame(vec![Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers }]);
    }

    fn drop_at(&mut self, pos: egui::Pos2, modifiers: Modifiers) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, false, modifiers);
        self.frame(vec![Event::ModifiersChanged(NONE)]);
        assert!(self.app.drag.is_none());
    }

    /// Verb und Ziel des offenen Kopierdialogs.
    fn asked(&self) -> Option<(Kind, usize, PathBuf)> {
        match &self.app.dialog {
            Some(Dialog::Transfer { kind, sources, dest, .. }) => Some((*kind, sources.len(), dest.into())),
            None => None,
            Some(_) => panic!("anderer Dialog"),
        }
    }
}

/// Leere Stelle in der rechten Liste.
const RIGHT: egui::Pos2 = pos2(900.0, 500.0);

#[test]
fn dragging_to_the_other_side_moves_after_asking() {
    let mut u = Ui_::new(&[("eins", "1"), ("zwei", "2"), ("drei", "3")], &[]);
    u.grab("eins", NONE);
    u.drop_at(RIGHT, NONE);
    assert_eq!(u.asked(), Some((Kind::Move, 1, u.path("r"))));
    assert!(u.path("l/eins").exists(), "erst nach der Nachfrage");
    u.key(Key::Enter, NONE);
    u.idle();
    assert_eq!(u.read("r/eins"), "1");
    assert!(!u.path("l/eins").exists());

    // Alles Markierte kommt mit, Strg kopiert.
    u.key(Key::A, CTRL);
    u.grab("zwei", CTRL);
    u.drop_at(RIGHT, CTRL);
    assert_eq!(u.asked(), Some((Kind::Copy, 2, u.path("r"))));
    u.key(Key::Enter, NONE);
    u.idle();
    assert_eq!((u.read("l/zwei"), u.read("r/zwei"), u.read("r/drei")), ("2".into(), "2".into(), "3".into()));
}

#[test]
fn dragging_onto_folders_and_cancelling() {
    let mut u = Ui_::new(&[("ablage/x", ""), ("notiz", "n"), ("rest", "")], &[("ziel/y", "")]);
    // Auf einen Ordner, drüben und auf derselben Seite.
    for (folder, dest) in [("ziel", "r/ziel"), ("ablage", "l/ablage")] {
        u.grab("notiz", NONE);
        let pos = u.find(folder).unwrap();
        u.drop_at(pos, NONE);
        assert_eq!(u.asked(), Some((Kind::Move, 1, u.path(dest))));
        u.key(Key::Escape, NONE);
        assert_eq!(u.asked(), None);
    }
    // Im selben Ordner, in sich selbst oder außerhalb losgelassen: nichts.
    let itself = u.find("ablage").unwrap();
    for (what, pos) in [("notiz", pos2(300.0, 500.0)), ("ablage", itself), ("notiz", pos2(-50.0, 300.0))] {
        u.grab(what, NONE);
        u.drop_at(pos, NONE);
        assert_eq!(u.asked(), None);
    }
    // Esc bricht ab, auch wenn die Maus erst danach losgelassen wird.
    u.grab("notiz", NONE);
    u.key(Key::Escape, NONE);
    u.drop_at(RIGHT, NONE);
    assert_eq!(u.asked(), None);
    // Eine nicht markierte Zeile nimmt fremde Markierungen nicht mit.
    u.app.panes[0].tab_mut().marked.insert("rest".into());
    u.grab("notiz", NONE);
    u.drop_at(RIGHT, NONE);
    assert_eq!(u.asked(), Some((Kind::Move, 1, u.path("r"))));
}

#[test]
fn small_pictures_in_the_list() {
    let mut u = Ui_::new(&[("kaputt.png", "kein Bild"), ("text.txt", "x")], &[]);
    // BMP mit 2 mal 2 Punkten, 24 Bit.
    let mut bmp = b"BM".to_vec();
    for n in [70u32, 0, 54, 40, 2, 2, 0x0018_0001, 0, 16, 0, 0, 0, 0] {
        bmp.extend(n.to_le_bytes());
    }
    bmp.extend([200u8; 16]);
    fs::write(u.path("l/bild.BMP"), bmp).unwrap();
    u.key(Key::R, CTRL);
    let pictures = |a: &App| a.thumbs.loaded(|k| matches!(k, thumbs::Key::Picture(_)));
    u.until("kleines Bild", |a| pictures(a) == 1);
    // Kaputte Bilder und andere Dateien behalten ihr Symbol.
    for _ in 0..20 {
        u.frame(vec![]);
    }
    assert_eq!(pictures(&u.app), 1);
}

#[test]
fn icons_are_loaded_once_per_type() {
    let mut u = Ui_::new(&[("a.txt", "1"), ("b.TXT", "2"), ("c.exe", "x"), ("sub/d", "")], &[("e.txt", "3")]);
    u.until("Symbole", |a| {
        a.thumbs.loaded(|k| matches!(k, thumbs::Key::Type(_))) == 1
            && a.thumbs.loaded(|k| matches!(k, thumbs::Key::Own(_))) == 1
    });
    for _ in 0..20 {
        u.frame(vec![]);
    }
    assert_eq!(u.app.thumbs.loaded(|k| !matches!(k, thumbs::Key::Network)), 2);
}

#[test]
fn click_beside_the_files_deselects() {
    let mut u = Ui_::new(&[("aaa", "1"), ("bbb", "2")], &[]);
    let nothing = |u: &Ui_| u.app.panes[0].tab().targets().is_empty();
    let on = |u: &mut Ui_, name: &str| {
        let pos = u.find(name).unwrap();
        u.click(pos);
        // Kein Doppelklick mit dem nächsten.
        u.time += 1.0;
    };
    let list = u.app.panes[0].tab().list_area;
    let free = [
        list.center_bottom() - vec2(0.0, 20.0),
        // Zeile mit der Anzahl unter der Liste
        pos2(list.center().x, list.max.y + 16.0),
    ];
    for pos in free {
        on(&mut u, "aaa");
        assert!(!nothing(&u));
        u.click(pos);
        assert!(nothing(&u), "{pos:?}");
        u.time += 1.0;
    }
    // Kein Befehl trifft jetzt noch etwas.
    for key in [Key::Delete, Key::F2, Key::F5] {
        u.key(key, NONE);
        assert!(matches!(&u.app.dialog, Some(Dialog::Message { .. })), "{key:?}");
        u.key(Key::Escape, NONE);
    }
    u.key(Key::Enter, NONE);
    u.text(" ");
    assert!(nothing(&u) && u.app.dialog.is_none());
    // Neu laden wählt nichts aus, die Pfeiltaste schon.
    u.key(Key::R, CTRL);
    u.idle();
    assert!(nothing(&u));
    u.key(Key::ArrowDown, NONE);
    assert_eq!(u.app.panes[0].tab().targets(), [u.path("l/aaa")]);
    u.key(Key::Escape, NONE);
    assert!(nothing(&u));
    assert!(u.path("l/aaa").exists() && u.path("l/bbb").exists());
}

#[test]
fn buttons_between_the_sides() {
    use middle::Action;
    let mut u = Ui_::new(&[("a.txt", "A"), ("b.zip", "")], &[("c.txt", "C")]);
    let press = |u: &mut Ui_, action| {
        let pos = u.ctx.read_response(middle::id(action)).unwrap().rect.center();
        u.click(pos);
        u.frame(vec![]);
        u.time += 1.0;
    };
    // Ohne Auswahl kommt nur ein Hinweis.
    u.key(Key::Home, NONE);
    for action in [Action::Unpack, Action::Pack, Action::Recycle] {
        press(&mut u, action);
        assert!(matches!(&u.app.dialog, Some(Dialog::Message { .. })), "{action:?}");
        u.key(Key::Escape, NONE);
    }
    u.key(Key::ArrowDown, NONE);
    press(&mut u, Action::Pack);
    assert!(matches!(&u.app.dialog, Some(Dialog::Zip { sources, .. }) if *sources == [u.path("l/a.txt")]));
    u.key(Key::Escape, NONE);
    press(&mut u, Action::Preview);
    assert!(u.app.preview.is_some());
    press(&mut u, Action::Preview);
    assert!(u.app.preview.is_none());
    // Löschen fragt nach und meint den Papierkorb. Die Auswahl bleibt.
    press(&mut u, Action::Recycle);
    assert!(matches!(&u.app.dialog, Some(Dialog::Recycle { paths }) if *paths == [u.path("l/a.txt")]));
    u.key(Key::Escape, NONE);
    assert_eq!(u.app.panes[0].tab().targets(), [u.path("l/a.txt")]);
    u.key(Key::End, NONE);
    press(&mut u, Action::Unpack);
    assert!(matches!(&u.app.dialog, Some(Dialog::Transfer { archive: Some(_), .. })));
    u.key(Key::Escape, NONE);
    // Es zählt die Seite, auf der man gerade ist.
    u.keys(&[Key::Tab, Key::End]);
    press(&mut u, Action::Recycle);
    assert!(matches!(&u.app.dialog, Some(Dialog::Recycle { paths }) if *paths == [u.path("r/c.txt")]));
    u.key(Key::Escape, NONE);
    assert!(u.path("l/a.txt").exists() && u.path("r/c.txt").exists());

    // Zwischen den Knöpfen verschiebt Ziehen die Trennlinie, auf ihnen nicht.
    let split = u.app.settings.split;
    let button = u.ctx.read_response(middle::id(Action::Pack)).unwrap().rect.center();
    let next = u.ctx.read_response(middle::id(Action::Preview)).unwrap().rect.center();
    for (pos, moves) in [(button, false), (button + (next - button) / 2.0, true)] {
        u.frame(vec![Event::PointerMoved(pos)]);
        u.button(pos, true, NONE);
        u.frame(vec![Event::PointerMoved(pos + vec2(40.0, 0.0))]);
        u.frame(vec![Event::PointerMoved(pos + vec2(80.0, 0.0))]);
        u.button(pos + vec2(80.0, 0.0), false, NONE);
        assert_eq!(u.app.settings.split != split, moves);
        assert!(u.app.dialog.is_none());
    }
}
