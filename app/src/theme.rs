//! Farben und Schriften.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Theme, Visuals,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub cursor: Color32,
    pub marked: Color32,
    pub marked_bg: Color32,
    pub folder: Color32,
    pub danger: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const DARK: Palette = Palette {
    bg: rgb(0x0F_1A1D),
    panel: rgb(0x15_2327),
    raised: rgb(0x1F_3238),
    line: rgb(0x2B_4148),
    text: rgb(0xDD_E7E8),
    dim: rgb(0x8A_A0A5),
    accent: rgb(0xF2_A541),
    on_accent: rgb(0x20_1503),
    cursor: rgb(0x23_4F59),
    marked: rgb(0xFF_BE66),
    marked_bg: rgb(0x33_2B1C),
    folder: rgb(0x5F_B7C4),
    danger: rgb(0xF0_7167),
};

pub const LIGHT: Palette = Palette {
    bg: rgb(0xE6_EDEE),
    panel: rgb(0xFB_FDFD),
    raised: rgb(0xDC_E6E8),
    line: rgb(0xBF_CED1),
    text: rgb(0x16_2A2F),
    dim: rgb(0x5A_7076),
    accent: rgb(0xB8_6A00),
    on_accent: rgb(0xFF_FFFF),
    cursor: rgb(0xBF_DFE5),
    marked: rgb(0x9A_4F00),
    marked_bg: rgb(0xFD_EED8),
    folder: rgb(0x1C_7C8C),
    danger: rgb(0xB9_2F26),
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn install(ctx: &egui::Context) {
    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.set_visuals_of(theme, visuals(theme, p));
    }
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(9.0, 4.0);
        s.interaction.selectable_labels = false;
        s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.5));
        s.spacing.scroll = egui::style::ScrollStyle::solid();
    });
    ctx.set_fonts(fonts(Vec::new()));
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
    let p = palette(dark);
    let rgb = |c: Color32| [c.r(), c.g(), c.b()];
    duo_core::title_bar::set_colors(dark, rgb(p.bg), rgb(p.text));
}

fn visuals(theme: Theme, p: &Palette) -> Visuals {
    let mut v = match theme {
        Theme::Dark => Visuals::dark(),
        Theme::Light => Visuals::light(),
    };
    let radius = CornerRadius::same(5);
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(9);
    v.menu_corner_radius = CornerRadius::same(9);
    v.extreme_bg_color = p.panel;
    v.text_edit_bg_color = Some(p.bg);
    v.faint_bg_color = p.raised;
    v.weak_text_color = Some(p.dim);
    v.selection.bg_fill = p.cursor;
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.error_fg_color = p.danger;
    let w = &mut v.widgets;
    for (state, fill, stroke, text) in [
        (&mut w.noninteractive, p.panel, p.line, p.text),
        (&mut w.inactive, p.raised, p.line, p.text),
        (&mut w.hovered, p.cursor, p.accent, p.text),
        (&mut w.active, p.cursor, p.accent, p.text),
        (&mut w.open, p.raised, p.accent, p.text),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.0, text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    v
}

fn system_font(file: &str) -> Option<Vec<u8>> {
    let root = std::env::var_os("SystemRoot")?;
    std::fs::read(std::path::Path::new(&root).join("Fonts").join(file)).ok()
}

/// Windows-Schriften zuerst, die mitgelieferten nur als Reserve.
pub fn fonts(extra: Vec<Vec<u8>>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    for (family, file) in [
        (FontFamily::Proportional, "segoeui.ttf"),
        (FontFamily::Monospace, "consola.ttf"),
    ] {
        if let Some(data) = system_font(file) {
            fonts
                .font_data
                .insert(file.to_owned(), Arc::new(FontData::from_owned(data)));
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, file.to_owned());
        }
    }
    for (i, data) in extra.into_iter().enumerate() {
        let name = format!("ostasien-{i}");
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(data)));
        for list in fonts.families.values_mut() {
            list.push(name.clone());
        }
    }
    fonts
}

/// Ostasiatische Schriften sind groß und werden erst bei Bedarf geladen.
pub fn needs_east_asian(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0xD7FF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF))
}

pub fn east_asian_fonts() -> Vec<Vec<u8>> {
    ["msyh.ttc", "YuGothR.ttc", "malgun.ttf"]
        .into_iter()
        .filter_map(system_font)
        .collect()
}
