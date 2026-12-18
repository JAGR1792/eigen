//! Paleta y tema visual estilo Pear Desktop / YouTube Music (`#030303` / `#212121` / `#FF0033`).

use egui::{Color32, Margin, Rounding, Stroke, Style, Visuals};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmbientColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl AmbientColor {
    pub fn surface_tint(self) -> Color32 {
        let base_r = 3.0 + self.r * 110.0;
        let base_g = 3.0 + self.g * 110.0;
        let base_b = 3.0 + self.b * 110.0;
        Color32::from_rgb(
            base_r.clamp(0.0, 255.0) as u8,
            base_g.clamp(0.0, 255.0) as u8,
            base_b.clamp(0.0, 255.0) as u8,
        )
    }
}

pub struct Palette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub pill: Color32,
    pub player_bar: Color32,
    pub hairline: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub ytm_red: Color32,
    pub google_blue: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(3, 3, 3),
    sidebar: Color32::from_rgb(3, 3, 3),
    surface: Color32::from_rgb(20, 20, 20),
    surface_hover: Color32::from_rgb(33, 33, 33),
    pill: Color32::from_rgb(33, 33, 33),
    player_bar: Color32::from_rgb(33, 33, 33),
    hairline: Color32::from_rgb(38, 38, 38),
    text_primary: Color32::from_rgb(255, 255, 255),
    text_secondary: Color32::from_rgb(204, 204, 204),
    text_muted: Color32::from_rgb(144, 144, 144),
    ytm_red: Color32::from_rgb(255, 0, 51),
    google_blue: Color32::from_rgb(66, 133, 244),
    warning: Color32::from_rgb(245, 158, 11),
    danger: Color32::from_rgb(239, 68, 68),
};

pub fn apply_theme(ctx: &egui::Context) {
    let mut style: Style = (*ctx.style()).clone();
    let mut visuals = Visuals::dark();

    visuals.panel_fill = DARK.bg;
    visuals.window_fill = DARK.surface;
    visuals.extreme_bg_color = DARK.pill;
    visuals.override_text_color = Some(DARK.text_primary);
    visuals.selection.bg_fill = DARK.ytm_red.linear_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0_f32, DARK.ytm_red);

    visuals.widgets.noninteractive.bg_fill = DARK.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.rounding = Rounding::same(8.0);

    visuals.widgets.inactive.bg_fill = DARK.pill;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.rounding = Rounding::same(8.0);

    visuals.widgets.hovered.bg_fill = DARK.surface_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.rounding = Rounding::same(8.0);

    visuals.widgets.active.bg_fill = DARK.surface_hover;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.rounding = Rounding::same(8.0);

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(10.0, 10.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.window_margin = Margin::same(16.0);
    style.spacing.scroll.bar_width = 6.0;

    install_cjk_fallback_fonts(ctx);
    ctx.set_style(style);
}

fn install_cjk_fallback_fonts(ctx: &egui::Context) {
    let candidates = [
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "cjk_fallback".to_owned(),
                egui::FontData::from_owned(bytes),
            );
            if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                family.push("cjk_fallback".to_owned());
            }
            ctx.set_fonts(fonts);
            break;
        }
    }
}

pub fn extract_ambient_color(bytes: &[u8]) -> Option<AmbientColor> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = img.thumbnail(24, 24).to_rgb8();
    let (mut sr, mut sg, mut sb, mut wsum) = (0f64, 0f64, 0f64, 0f64);

    for px in small.pixels() {
        let r = px[0] as f64 / 255.0;
        let g = px[1] as f64 / 255.0;
        let b = px[2] as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = if max > 0.01 { (max - min) / max } else { 0.0 };
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if !(0.06..=0.92).contains(&lum) {
            continue;
        }
        let w = 0.2 + sat * 1.8;
        sr += r * w;
        sg += g * w;
        sb += b * w;
        wsum += w;
    }

    if wsum <= 0.0 {
        return None;
    }
    let scale = 0.18 / (sr.max(sg).max(sb) / wsum).max(0.01);
    Some(AmbientColor {
        r: ((sr / wsum) * scale).clamp(0.0, 0.18) as f32,
        g: ((sg / wsum) * scale).clamp(0.0, 0.18) as f32,
        b: ((sb / wsum) * scale).clamp(0.0, 0.18) as f32,
    })
}

pub fn placeholder_color(id: &str) -> Color32 {
    let mut hash: u32 = 2166136261;
    for b in id.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let palette = [
        Color32::from_rgb(42, 28, 56),
        Color32::from_rgb(24, 42, 58),
        Color32::from_rgb(52, 28, 32),
        Color32::from_rgb(24, 48, 40),
    ];
    palette[(hash as usize) % palette.len()]
}
