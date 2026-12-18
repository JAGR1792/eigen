//! Iconos vectoriales nítidos dibujados con `egui::Painter`.

use egui::{pos2, vec2, Color32, Rect, Response, Sense, Stroke, Ui};

#[derive(Debug, Clone, Copy)]
pub enum Icon {
    Menu,
    Play,
    Pause,
    Next,
    Prev,
    Search,
    Back,
    Forward,
    Home,
    Explore,
    Library,
    User,
    Queue,
    VolumeOn,
    VolumeOff,
    Repeat,
    Settings,
    History,
    Cast,
    Shuffle,
    Download,
    Equalizer,
    Plugins,
    MiniPlayer,
    ThumbDown,
    Plus,
    Trash,
    Timer,
    MoreVert,
}

pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, color: Color32, hover_bg: bool) -> Response {
    let btn_size = vec2(size + 14.0, size + 14.0);
    let (rect, resp) = ui.allocate_exact_size(btn_size, Sense::click());
    if hover_bg && resp.hovered() {
        ui.painter()
            .circle_filled(rect.center(), btn_size.x * 0.48, Color32::from_white_alpha(20));
    }
    let icon_rect = Rect::from_center_size(rect.center(), vec2(size, size));
    let tint = if resp.hovered() { Color32::WHITE } else { color };
    draw_icon(ui.painter(), icon_rect, icon, tint);
    resp
}

pub fn draw_icon(p: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let w = rect.width();
    let h = rect.height();
    let stroke = Stroke::new((w * 0.11).max(1.5_f32), color);

    match icon {
        Icon::Menu => {
            for dy in [-0.28_f32, 0.0, 0.28] {
                let y = c.y + h * dy;
                p.line_segment([pos2(c.x - w * 0.36, y), pos2(c.x + w * 0.36, y)], stroke);
            }
        }
        Icon::Play => {
            let pts = vec![
                pos2(c.x - w * 0.24, c.y - h * 0.34),
                pos2(c.x + w * 0.34, c.y),
                pos2(c.x - w * 0.24, c.y + h * 0.34),
            ];
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Pause => {
            let bw = (w * 0.18).max(2.5_f32);
            let bh = h * 0.62;
            p.rect_filled(Rect::from_center_size(pos2(c.x - w * 0.18, c.y), vec2(bw, bh)), 1.5, color);
            p.rect_filled(Rect::from_center_size(pos2(c.x + w * 0.18, c.y), vec2(bw, bh)), 1.5, color);
        }
        Icon::Next => {
            let pts = vec![
                pos2(c.x - w * 0.30, c.y - h * 0.28),
                pos2(c.x + w * 0.14, c.y),
                pos2(c.x - w * 0.30, c.y + h * 0.28),
            ];
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
            p.line_segment([pos2(c.x + w * 0.26, c.y - h * 0.28), pos2(c.x + w * 0.26, c.y + h * 0.28)], stroke);
        }
        Icon::Prev => {
            let pts = vec![
                pos2(c.x + w * 0.30, c.y - h * 0.28),
                pos2(c.x - w * 0.14, c.y),
                pos2(c.x + w * 0.30, c.y + h * 0.28),
            ];
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
            p.line_segment([pos2(c.x - w * 0.26, c.y - h * 0.28), pos2(c.x - w * 0.26, c.y + h * 0.28)], stroke);
        }
        Icon::Search => {
            let center = pos2(c.x - w * 0.08, c.y - h * 0.08);
            p.circle_stroke(center, w * 0.26, stroke);
            p.line_segment([pos2(center.x + w * 0.19, center.y + h * 0.19), pos2(c.x + w * 0.36, c.y + h * 0.36)], stroke);
        }
        Icon::Back => {
            p.line_segment([pos2(c.x + w * 0.16, c.y - h * 0.28), pos2(c.x - w * 0.18, c.y)], stroke);
            p.line_segment([pos2(c.x - w * 0.18, c.y), pos2(c.x + w * 0.16, c.y + h * 0.28)], stroke);
        }
        Icon::Forward => {
            p.line_segment([pos2(c.x - w * 0.16, c.y - h * 0.28), pos2(c.x + w * 0.18, c.y)], stroke);
            p.line_segment([pos2(c.x + w * 0.18, c.y), pos2(c.x - w * 0.16, c.y + h * 0.28)], stroke);
        }
        Icon::Home => {
            p.line_segment([pos2(c.x - w * 0.36, c.y - h * 0.04), pos2(c.x, c.y - h * 0.36)], stroke);
            p.line_segment([pos2(c.x, c.y - h * 0.36), pos2(c.x + w * 0.36, c.y - h * 0.04)], stroke);
            p.rect_stroke(
                Rect::from_min_max(pos2(c.x - w * 0.26, c.y - h * 0.04), pos2(c.x + w * 0.26, c.y + h * 0.34)),
                1.5,
                stroke,
            );
        }
        Icon::Explore => {
            p.circle_stroke(c, w * 0.36, stroke);
            let diamond = vec![
                pos2(c.x + w * 0.16, c.y - h * 0.16),
                pos2(c.x + w * 0.06, c.y + h * 0.06),
                pos2(c.x - w * 0.16, c.y + h * 0.16),
                pos2(c.x - w * 0.06, c.y - h * 0.06),
            ];
            p.add(egui::Shape::convex_polygon(diamond, color, Stroke::NONE));
        }
        Icon::Library => {
            for dy in [-0.24_f32, 0.0, 0.24] {
                let y = c.y + h * dy;
                p.line_segment([pos2(c.x - w * 0.32, y), pos2(c.x + w * 0.32, y)], stroke);
            }
        }
        Icon::User => {
            p.circle_stroke(pos2(c.x, c.y - h * 0.14), w * 0.18, stroke);
            p.line_segment([pos2(c.x - w * 0.28, c.y + h * 0.32), pos2(c.x + w * 0.28, c.y + h * 0.32)], stroke);
        }
        Icon::Queue => {
            for dy in [-0.24_f32, 0.0, 0.24] {
                let y = c.y + h * dy;
                p.line_segment([pos2(c.x - w * 0.30, y), pos2(c.x + w * 0.16, y)], stroke);
            }
            let tri = vec![
                pos2(c.x + w * 0.22, c.y + h * 0.10),
                pos2(c.x + w * 0.38, c.y + h * 0.22),
                pos2(c.x + w * 0.22, c.y + h * 0.34),
            ];
            p.add(egui::Shape::convex_polygon(tri, color, Stroke::NONE));
        }
        Icon::VolumeOn => {
            let speaker = vec![
                pos2(c.x - w * 0.34, c.y - h * 0.14),
                pos2(c.x - w * 0.16, c.y - h * 0.14),
                pos2(c.x + w * 0.06, c.y - h * 0.32),
                pos2(c.x + w * 0.06, c.y + h * 0.32),
                pos2(c.x - w * 0.16, c.y + h * 0.14),
                pos2(c.x - w * 0.34, c.y + h * 0.14),
            ];
            p.add(egui::Shape::convex_polygon(speaker, color, Stroke::NONE));
            p.line_segment([pos2(c.x + w * 0.22, c.y - h * 0.16), pos2(c.x + w * 0.22, c.y + h * 0.16)], stroke);
            p.line_segment([pos2(c.x + w * 0.36, c.y - h * 0.26), pos2(c.x + w * 0.36, c.y + h * 0.26)], stroke);
        }
        Icon::VolumeOff => {
            let speaker = vec![
                pos2(c.x - w * 0.34, c.y - h * 0.14),
                pos2(c.x - w * 0.16, c.y - h * 0.14),
                pos2(c.x + w * 0.04, c.y - h * 0.30),
                pos2(c.x + w * 0.04, c.y + h * 0.30),
                pos2(c.x - w * 0.16, c.y + h * 0.14),
                pos2(c.x - w * 0.34, c.y + h * 0.14),
            ];
            p.add(egui::Shape::convex_polygon(speaker, color, Stroke::NONE));
            p.line_segment([pos2(c.x + w * 0.16, c.y - h * 0.14), pos2(c.x + w * 0.38, c.y + h * 0.14)], stroke);
            p.line_segment([pos2(c.x + w * 0.38, c.y - h * 0.14), pos2(c.x + w * 0.16, c.y + h * 0.14)], stroke);
        }
        Icon::Repeat => {
            p.rect_stroke(Rect::from_center_size(c, vec2(w * 0.64, h * 0.44)), 4.0, stroke);
        }
        Icon::Settings => {
            p.circle_stroke(c, w * 0.22, stroke);
            for i in 0..6 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_3;
                let inner = pos2(c.x + a.cos() * w * 0.26, c.y + a.sin() * h * 0.26);
                let outer = pos2(c.x + a.cos() * w * 0.40, c.y + a.sin() * h * 0.40);
                p.line_segment([inner, outer], stroke);
            }
        }
        Icon::History => {
            p.circle_stroke(c, w * 0.34, stroke);
            p.line_segment([c, pos2(c.x, c.y - h * 0.18)], stroke);
            p.line_segment([c, pos2(c.x + w * 0.14, c.y + h * 0.08)], stroke);
        }
        Icon::Cast => {
            p.rect_stroke(Rect::from_center_size(c, vec2(w * 0.72, h * 0.52)), 2.5, stroke);
            let corner = pos2(c.x - w * 0.26, c.y + h * 0.18);
            p.circle_filled(corner, w * 0.08, color);
        }
        Icon::Shuffle => {
            p.line_segment([pos2(c.x - w * 0.36, c.y - h * 0.22), pos2(c.x - w * 0.08, c.y - h * 0.22)], stroke);
            p.line_segment([pos2(c.x - w * 0.08, c.y - h * 0.22), pos2(c.x + w * 0.12, c.y + h * 0.22)], stroke);
            p.line_segment([pos2(c.x + w * 0.12, c.y + h * 0.22), pos2(c.x + w * 0.34, c.y + h * 0.22)], stroke);
            p.line_segment([pos2(c.x - w * 0.36, c.y + h * 0.22), pos2(c.x - w * 0.08, c.y + h * 0.22)], stroke);
            p.line_segment([pos2(c.x - w * 0.08, c.y + h * 0.22), pos2(c.x + w * 0.12, c.y - h * 0.22)], stroke);
            p.line_segment([pos2(c.x + w * 0.12, c.y - h * 0.22), pos2(c.x + w * 0.34, c.y - h * 0.22)], stroke);
            p.line_segment([pos2(c.x + w * 0.24, c.y - h * 0.32), pos2(c.x + w * 0.36, c.y - h * 0.22)], stroke);
            p.line_segment([pos2(c.x + w * 0.24, c.y + h * 0.32), pos2(c.x + w * 0.36, c.y + h * 0.22)], stroke);
        }
        Icon::Download => {
            p.line_segment([pos2(c.x, c.y - h * 0.34), pos2(c.x, c.y + h * 0.14)], stroke);
            p.line_segment([pos2(c.x - w * 0.22, c.y - h * 0.06), pos2(c.x, c.y + h * 0.16)], stroke);
            p.line_segment([pos2(c.x + w * 0.22, c.y - h * 0.06), pos2(c.x, c.y + h * 0.16)], stroke);
            p.line_segment([pos2(c.x - w * 0.32, c.y + h * 0.32), pos2(c.x + w * 0.32, c.y + h * 0.32)], stroke);
        }
        Icon::Equalizer => {
            for (dx, top, bot) in [(-0.28_f32, -0.10, 0.32), (0.0, -0.34, 0.32), (0.28, -0.22, 0.32)] {
                let x = c.x + w * dx;
                p.line_segment([pos2(x, c.y + h * top), pos2(x, c.y + h * bot)], stroke);
            }
        }
        Icon::Plugins => {
            let r = w * 0.24;
            p.rect_stroke(Rect::from_center_size(pos2(c.x, c.y + h * 0.06), vec2(r * 2.0, r * 1.6)), 3.0, stroke);
            p.line_segment([pos2(c.x - w * 0.14, c.y - h * 0.14), pos2(c.x - w * 0.14, c.y - h * 0.36)], stroke);
            p.line_segment([pos2(c.x + w * 0.14, c.y - h * 0.14), pos2(c.x + w * 0.14, c.y - h * 0.36)], stroke);
            p.line_segment([pos2(c.x, c.y + h * 0.26), pos2(c.x, c.y + h * 0.38)], stroke);
        }
        Icon::MiniPlayer => {
            p.rect_stroke(Rect::from_center_size(c, vec2(w * 0.76, h * 0.56)), 2.5, stroke);
            p.rect_filled(
                Rect::from_min_max(pos2(c.x + w * 0.02, c.y + h * 0.02), pos2(c.x + w * 0.32, c.y + h * 0.22)),
                1.5,
                color,
            );
        }
        Icon::ThumbDown => {
            p.rect_stroke(
                Rect::from_min_max(pos2(c.x - w * 0.26, c.y - h * 0.28), pos2(c.x + w * 0.12, c.y + h * 0.06)),
                2.0,
                stroke,
            );
            p.line_segment([pos2(c.x - w * 0.02, c.y + h * 0.08), pos2(c.x - w * 0.10, c.y + h * 0.34)], stroke);
            p.line_segment([pos2(c.x + w * 0.28, c.y - h * 0.28), pos2(c.x + w * 0.28, c.y + h * 0.06)], stroke);
        }
        Icon::Plus => {
            p.line_segment([pos2(c.x - w * 0.32, c.y), pos2(c.x + w * 0.32, c.y)], stroke);
            p.line_segment([pos2(c.x, c.y - h * 0.32), pos2(c.x, c.y + h * 0.32)], stroke);
        }
        Icon::Trash => {
            p.line_segment([pos2(c.x - w * 0.32, c.y - h * 0.22), pos2(c.x + w * 0.32, c.y - h * 0.22)], stroke);
            p.rect_stroke(
                Rect::from_min_max(pos2(c.x - w * 0.22, c.y - h * 0.22), pos2(c.x + w * 0.22, c.y + h * 0.32)),
                2.0,
                stroke,
            );
            p.line_segment([pos2(c.x - w * 0.10, c.y - h * 0.32), pos2(c.x + w * 0.10, c.y - h * 0.32)], stroke);
        }
        Icon::Timer => {
            p.circle_stroke(pos2(c.x, c.y + h * 0.04), w * 0.32, stroke);
            p.line_segment([pos2(c.x - w * 0.12, c.y - h * 0.34), pos2(c.x + w * 0.12, c.y - h * 0.34)], stroke);
            p.line_segment([pos2(c.x, c.y + h * 0.04), pos2(c.x, c.y - h * 0.14)], stroke);
            p.line_segment([pos2(c.x, c.y + h * 0.04), pos2(c.x + w * 0.14, c.y + h * 0.10)], stroke);
        }
        Icon::MoreVert => {
            let r = (w * 0.08).max(1.5);
            for dy in [-0.28_f32, 0.0, 0.28] {
                p.circle_filled(pos2(c.x, c.y + h * dy), r, color);
            }
        }
    }
}

pub fn ytm_brand_badge(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
    let p = ui.painter();
    p.circle_filled(rect.center(), 13.0, Color32::from_rgb(255, 0, 51));
    p.circle_stroke(rect.center(), 8.5, Stroke::new(1.3_f32, Color32::WHITE));
    draw_icon(p, Rect::from_center_size(rect.center(), vec2(11.0, 11.0)), Icon::Play, Color32::WHITE);
}
