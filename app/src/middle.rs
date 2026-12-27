//! Knöpfe in der Leiste zwischen den beiden Seiten.

use crate::theme::Palette;
use eframe::egui::{
    pos2, vec2, Align2, Color32, FontId, Id, Painter, Pos2, Rect, Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo,
};

/// Breite der Leiste.
pub const WIDTH: f32 = 42.0;
const BUTTON: f32 = 34.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Unpack,
    Pack,
    Preview,
    Recycle,
}

const BUTTONS: [(Action, &str, &str); 4] = [
    (Action::Unpack, "ZIP entpacken", "Alt+F9"),
    (Action::Pack, "ZIP erstellen", "Alt+F5"),
    (Action::Preview, "Vorschau", "Strg+Q"),
    (Action::Recycle, "Löschen (in den Papierkorb)", "F8"),
];

pub fn id(action: Action) -> Id {
    Id::unique(("mitte", action as u8))
}

/// Zeichnet die Knöpfe gleichmäßig über die Höhe verteilt und meldet den
/// angeklickten.
pub fn show(ui: &Ui, area: Rect, preview_open: bool, pal: &Palette) -> Option<Action> {
    let mut clicked = None;
    let step = area.height() / BUTTONS.len() as f32;
    let size = BUTTON.min(step - 2.0);
    for (i, (action, label, key)) in BUTTONS.into_iter().enumerate() {
        let center = pos2(area.center().x, area.min.y + step * (i as f32 + 0.5));
        let rect = Rect::from_center_size(center, vec2(BUTTON, size));
        // Auch Ziehen annehmen, sonst reagiert die Trennlinie dahinter mit.
        let r = ui
            .interact(rect, id(action), Sense::click_and_drag())
            .on_hover_text(format!("{label}\n{key}"));
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
        if r.clicked() {
            clicked = Some(action);
        }
        let on = action == Action::Preview && preview_open;
        let look = ui.style().interact_selectable(&r, on);
        let edge = if on { pal.accent } else { look.bg_stroke.color };
        let p = ui.painter();
        p.rect(rect, 5.0, look.bg_fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        draw(p, center, action, pal);
    }
    clicked
}

fn draw(p: &Painter, c: Pos2, action: Action, pal: &Palette) {
    let at = |x: f32, y: f32| c + vec2(x, y);
    let line = |points: &[Pos2], width: f32, color: Color32| {
        p.add(Shape::line(points.to_vec(), Stroke::new(width, color)));
    };
    match action {
        // Beschriftete Kiste, Pfeil heraus oder hinein.
        Action::Unpack | Action::Pack => {
            let up = action == Action::Unpack;
            let chest = Rect::from_min_max(at(-12.0, 0.0), at(12.0, 12.0));
            p.rect_filled(chest, 2.0, pal.folder);
            p.text(chest.center(), Align2::CENTER_CENTER, "ZIP", FontId::proportional(10.5), pal.panel);
            let (tip, end) = if up { (-13.0, -2.5) } else { (-2.0, -12.5) };
            let back = if up { 5.0 } else { -5.0 };
            line(&[at(0.0, end), at(0.0, tip + back / 2.0)], 2.2, pal.accent);
            let head = vec![at(-5.0, tip + back), at(0.0, tip), at(5.0, tip + back)];
            p.add(Shape::convex_polygon(head, pal.accent, Stroke::NONE));
        }
        // Blatt mit Lupe.
        Action::Preview => {
            let sheet = [at(3.0, 11.0), at(-10.0, 11.0), at(-10.0, -12.0), at(2.0, -12.0), at(7.0, -7.0), at(7.0, -4.0)];
            line(&sheet, 1.5, pal.text);
            line(&[at(2.0, -12.0), at(2.0, -7.0), at(7.0, -7.0)], 1.2, pal.text);
            for (y, x) in [(-6.0, -1.0), (-2.0, -2.0), (2.0, -3.0), (6.0, -2.0)] {
                line(&[at(-7.0, y), at(x, y)], 1.2, pal.dim);
            }
            line(&[at(7.5, 6.5), at(12.0, 11.0)], 2.6, pal.accent);
            p.circle(at(4.5, 3.0), 5.0, pal.panel, Stroke::new(1.8, pal.accent));
        }
        // Mülleimer.
        Action::Recycle => {
            let color = pal.danger;
            line(&[at(-10.0, -8.0), at(10.0, -8.0)], 1.8, color);
            line(&[at(-3.5, -8.0), at(-3.5, -11.5), at(3.5, -11.5), at(3.5, -8.0)], 1.6, color);
            line(&[at(-8.0, -8.0), at(-6.5, 12.0), at(6.5, 12.0), at(8.0, -8.0)], 1.8, color);
            for x in [-3.0, 0.0, 3.0] {
                line(&[at(x, -4.0), at(x, 8.0)], 1.3, color);
            }
        }
    }
}
