//! Vorschau (Strg+Q) auf der Seite gegenüber der aktiven.

use crate::app::Msg;
use crate::dialogs;
use crate::theme::Palette;
use duo_core::format;
use duo_core::preview::{self, Picture, Preview};
use eframe::egui::{
    self, pos2, vec2, Align2, Button, Color32, ColorImage, FontId, Label, Rect, RichText, Stroke, TextureHandle,
    TextureOptions, Ui,
};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime};

/// Längste Seite der Vorschau in Pixeln.
const MAX: u32 = 1600;

/// Eintrag unter dem Cursor. Ändert sich die Datei, ändert sich auch das.
#[derive(Clone, PartialEq)]
pub struct Target {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

pub struct PreviewPane {
    target: Option<Target>,
    page: u32,
    generation: u64,
    /// Erst nach kurzer Ruhe laden, damit schnelles Blättern flüssig bleibt.
    due: Option<Instant>,
    loading: bool,
    pub shown: Option<Result<Preview, String>>,
    texture: Option<TextureHandle>,
    offset: f32,
}

impl PreviewPane {
    pub fn new() -> Self {
        Self {
            target: None,
            page: 0,
            generation: 0,
            due: None,
            loading: false,
            shown: None,
            texture: None,
            offset: 0.0,
        }
    }

    pub fn follow(&mut self, target: Option<Target>, tx: &Sender<Msg>, ctx: &egui::Context) {
        if self.target != target {
            self.target = target;
            self.page = 0;
            self.offset = 0.0;
            self.shown = None;
            self.texture = None;
            self.reload(Duration::from_millis(120));
        }
        let Some(due) = self.due.filter(|_| !self.loading) else { return };
        let now = Instant::now();
        if now < due {
            ctx.request_repaint_after(due - now);
            return;
        }
        self.due = None;
        let Some(t) = &self.target else { return };
        if t.is_dir {
            self.shown = Some(Ok(Preview::Folder));
            return;
        }
        self.loading = true;
        let (path, page, generation) = (t.path.clone(), self.page, self.generation);
        let (tx, ctx) = (tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| preview::load(&path, page, MAX))
                .unwrap_or_else(|_| Err("Diese Datei lässt sich nicht anzeigen.".into()));
            let _ = tx.send(Msg::Previewed(generation, result));
            ctx.request_repaint();
        });
    }

    fn reload(&mut self, wait: Duration) {
        self.generation += 1;
        self.due = Some(Instant::now() + wait);
    }

    pub fn accept(&mut self, generation: u64, result: Result<Preview, String>, ctx: &egui::Context) {
        self.loading = false;
        if generation != self.generation {
            return;
        }
        if let Ok(Preview::Image { picture, .. } | Preview::Pdf { picture, .. }) = &result {
            self.texture = Some(upload(ctx, picture));
        }
        self.shown = Some(result);
    }

    /// Zeichnet die Vorschau; `true` heißt: schließen.
    pub fn show(&mut self, ui: &mut Ui, pal: &Palette) -> bool {
        let mut close = false;
        let mut turn = None;
        egui::Frame::new()
            .fill(pal.panel)
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(6)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(ui.available_height());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Vorschau").strong().color(pal.accent));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("Schließen").on_hover_text("Strg+Q").clicked();
                        let name = self
                            .target
                            .as_ref()
                            .and_then(|t| t.path.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(Label::new(name).truncate());
                        });
                    });
                });
                match &self.shown {
                    Some(Ok(Preview::Image { original: (w, h), .. })) => {
                        info(ui, &format!("{w} × {h} Pixel  ·  {}", self.size()), pal);
                        self.picture(ui);
                    }
                    Some(Ok(Preview::Pdf { page, pages, .. })) => {
                        let (page, pages) = (*page, *pages);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(page > 0, Button::new("‹ Zurück")).clicked() {
                                turn = Some(page - 1);
                            }
                            ui.label(format!("Seite {} von {}", page + 1, format::number(pages.into())));
                            if ui.add_enabled(page + 1 < pages, Button::new("Weiter ›")).clicked() {
                                turn = Some(page + 1);
                            }
                        });
                        self.picture(ui);
                    }
                    Some(Ok(Preview::Text(doc))) => {
                        let mut text = format!("{}  ·  {}", self.size(), if doc.binary { "Binärdatei" } else { doc.encoding });
                        if doc.truncated() {
                            text += &format!("  ·  nur die ersten {} geladen", format::size(doc.bytes.len() as u64));
                        }
                        info(ui, &text, pal);
                        dialogs::document(ui, doc, doc.binary, &mut self.offset, false, pal);
                    }
                    Some(Ok(Preview::Folder)) => middle(ui, "Ordner. Enter öffnet ihn.", pal.dim),
                    Some(Err(e)) => {
                        ui.add_space(12.0);
                        ui.add(Label::new(RichText::new(e).color(pal.danger)).wrap());
                    }
                    None if self.target.is_none() => middle(ui, "Setze den Cursor auf eine Datei.", pal.dim),
                    None => middle(ui, "Wird geladen …", pal.dim),
                }
            });
        if let Some(page) = turn {
            self.page = page;
            self.reload(Duration::ZERO);
            ui.ctx().request_repaint();
        }
        close
    }

    fn size(&self) -> String {
        format::size(self.target.as_ref().map_or(0, |t| t.size))
    }

    fn picture(&self, ui: &Ui) {
        let Some(texture) = &self.texture else { return };
        let area = ui.available_rect_before_wrap();
        // Kleine Bilder nicht aufblasen, sonst werden sie unscharf.
        let natural = texture.resolution_vec2() / ui.ctx().pixels_per_point();
        let scale = (area.width() / natural.x).min(area.height() / natural.y).min(1.0);
        let rect = Rect::from_center_size(area.center(), natural * scale);
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), rect, whole, Color32::WHITE);
    }
}

fn upload(ctx: &egui::Context, p: &Picture) -> TextureHandle {
    let image = ColorImage::from_rgba_unmultiplied([p.width as usize, p.height as usize], &p.pixels);
    ctx.load_texture("vorschau", image, TextureOptions::LINEAR)
}

fn info(ui: &mut Ui, text: &str, pal: &Palette) {
    ui.add(Label::new(RichText::new(text).small().color(pal.dim)).truncate());
}

fn middle(ui: &Ui, text: &str, color: Color32) {
    let area = ui.available_rect_before_wrap();
    ui.painter().text(
        area.center_top() + vec2(0.0, 40.0),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(13.5),
        color,
    );
}
