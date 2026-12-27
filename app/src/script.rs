//! Nur in Debug-Builds: spielt Tasten aus `DUO_SCRIPT` ab und speichert
//! Bildschirmfotos des eigenen Fensters. So lässt sich das Aussehen prüfen,
//! ohne Maus und Tastatur des Benutzers zu übernehmen.
//!
//! Beispiel: `End F5 foto:C:\Temp\kopieren.bmp text:abc Esc ende`

use eframe::egui::{self, Event, Key, Modifiers, ViewportCommand};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub struct Script {
    steps: VecDeque<String>,
    next: Instant,
}

impl Script {
    pub fn from_env() -> Option<Self> {
        let text = std::env::var("DUO_SCRIPT").ok()?;
        Some(Self {
            steps: text.split_whitespace().map(str::to_owned).collect(),
            next: Instant::now() + Duration::from_millis(1200),
        })
    }

    pub fn feed(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Echte Eingaben gehören dem Benutzer, nicht dem Testfenster.
        raw.events.retain(|e| {
            !matches!(e, Event::Key { .. } | Event::Text(_) | Event::PointerMoved(_) | Event::PointerButton { .. })
        });
        if Instant::now() < self.next {
            return;
        }
        let Some(step) = self.steps.pop_front() else { return };
        self.next = Instant::now() + Duration::from_millis(250);
        if let Some(path) = step.strip_prefix("foto:") {
            let path = path.to_owned();
            ctx.request_screenshot(move |image| save_bmp(&path, &image));
        } else if let Some(text) = step.strip_prefix("text:") {
            raw.events.push(Event::Text(text.to_owned()));
        } else if let Some(ms) = step.strip_prefix("warte:").and_then(|t| t.parse().ok()) {
            self.next = Instant::now() + Duration::from_millis(ms);
        } else if let Some((button, at)) = step.split_once("klick:") {
            let button = match button {
                "rechts" => egui::PointerButton::Secondary,
                _ => egui::PointerButton::Primary,
            };
            if let Some((Ok(x), Ok(y))) = at.split_once(',').map(|(x, y)| (x.parse(), y.parse())) {
                let pos = egui::pos2(x, y);
                raw.events.push(Event::PointerMoved(pos));
                for pressed in [true, false] {
                    raw.events.push(Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
                }
            }
        } else if let Some((what, at)) = step.split_once("maus:") {
            // `drueckmaus:x,y`, `ziehmaus:x,y`, `losmaus:x,y`
            if let Some((Ok(x), Ok(y))) = at.split_once(',').map(|(x, y)| (x.parse(), y.parse())) {
                let pos = egui::pos2(x, y);
                raw.events.push(Event::PointerMoved(pos));
                if what != "zieh" {
                    let (button, modifiers) = (egui::PointerButton::Primary, Modifiers::NONE);
                    raw.events.push(Event::PointerButton { pos, button, pressed: what == "drueck", modifiers });
                }
            }
        } else if step == "ende" {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            let (modifiers, name) = match step.strip_prefix("Strg+") {
                Some(rest) => (Modifiers { ctrl: true, command: true, ..Modifiers::NONE }, rest),
                None => match step.strip_prefix("Alt+") {
                    Some(rest) => (Modifiers { alt: true, ..Modifiers::NONE }, rest),
                    None => (Modifiers::NONE, step.as_str()),
                },
            };
            if let Some(key) = Key::from_name(name) {
                for pressed in [true, false] {
                    raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                }
            }
        }
    }
}

fn save_bmp(path: &str, image: &egui::ColorImage) {
    let [w, h] = image.resolution();
    let data = (w * h * 4) as u32;
    let mut out = b"BM".to_vec();
    out.extend((54 + data).to_le_bytes());
    out.extend([0; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((-(h as i32)).to_le_bytes());
    out.extend([1, 0, 32, 0]);
    out.extend([0; 24]);
    for p in image.pixels() {
        out.extend([p.b(), p.g(), p.r(), 255]);
    }
    let _ = std::fs::write(path, out);
}
