//! Zeichnet die Titelleiste. Bedient wird sie von Windows, siehe
//! `duo_core::title_bar`. Darum gehen die Knöpfe auch bei offenen Dialogen.

use crate::theme::Palette;
use duo_core::title_bar::{self, Button, BUTTON, HEIGHT};
use eframe::egui::{pos2, vec2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle, Ui};

pub fn show(ui: &Ui, bar: Rect, icon: &TextureHandle, pal: &Palette) {
    let p = ui.painter();
    let (focused, maximized) = ui.input(|i| (i.focused, i.viewport().maximized.unwrap_or(false)));
    let color = if focused { pal.text } else { pal.dim };

    // Mitte des Fensters, nicht des Platzes neben den Knöpfen.
    let name = p.layout_no_wrap("DuoCommander".to_owned(), FontId::proportional(13.0), color);
    let (size, gap) = (16.0, 7.0);
    let left = (bar.center().x - (size + gap + name.size().x) / 2.0).round();
    let place = Rect::from_center_size(pos2(left + size / 2.0, bar.center().y), vec2(size, size));
    p.image(icon.id(), place, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    p.galley(pos2(left + size + gap, (bar.center().y - name.size().y / 2.0).round()), name, color);

    // Die Größe in egui (Strg und Plus) ändert die Knöpfe nicht.
    let zoom = bar.height() / HEIGHT;
    let hovered = title_bar::hovered();
    for (i, button) in [Button::Close, Button::Maximize, Button::Minimize].into_iter().enumerate() {
        let right = bar.max.x - i as f32 * BUTTON * zoom;
        let rect = Rect::from_min_max(pos2(right - BUTTON * zoom, bar.min.y), pos2(right, bar.max.y));
        let on = hovered == Some(button);
        let mut ink = color;
        if on && button == Button::Close {
            p.rect_filled(rect, 0.0, Color32::from_rgb(196, 43, 28));
            ink = Color32::WHITE;
        } else if on {
            p.rect_filled(rect, 0.0, pal.raised.lerp_to_gamma(pal.line, 0.5));
        }
        draw(p, rect.center(), button, maximized, Stroke::new(1.0, ink), zoom);
    }
}

fn draw(p: &Painter, c: Pos2, button: Button, maximized: bool, stroke: Stroke, zoom: f32) {
    let at = |x: f32, y: f32| c + vec2(x, y) * zoom;
    match button {
        Button::Close => {
            p.line_segment([at(-5.0, -5.0), at(5.0, 5.0)], stroke);
            p.line_segment([at(-5.0, 5.0), at(5.0, -5.0)], stroke);
        }
        Button::Maximize if maximized => {
            p.rect_stroke(Rect::from_min_max(at(-5.0, -3.0), at(3.0, 5.0)), 1.0, stroke, StrokeKind::Inside);
            p.add(Shape::line(vec![at(-2.5, -4.5), at(4.5, -4.5), at(4.5, 2.5)], stroke));
        }
        Button::Maximize => {
            p.rect_stroke(Rect::from_min_max(at(-5.0, -5.0), at(5.0, 5.0)), 1.0, stroke, StrokeKind::Inside);
        }
        Button::Minimize => {
            p.line_segment([at(-5.0, 0.5), at(5.0, 0.5)], stroke);
        }
    }
}
