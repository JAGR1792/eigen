//! Vista compacta de Mini-Reproductor (Picture-in-Picture / Always-on-Top).

use egui::{pos2, vec2, Align, Color32, Frame, Layout, Margin, Rect, RichText, Sense, TextureHandle};

use crate::ui::icons::{self, Icon};
use crate::ui::theme::{self, Palette};
use crate::ytmusic::LikeStatus;

#[derive(Default)]
pub struct MiniPlayerActions {
    pub toggle_play: bool,
    pub next: bool,
    pub prev: bool,
    pub toggle_like: bool,
    pub exit_mini: bool,
    pub seek_frac: Option<f32>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_mini_player(
    ctx: &egui::Context,
    palette: Palette,
    track_id: Option<&str>,
    title: &str,
    artist: &str,
    tex: Option<&TextureHandle>,
    is_playing: bool,
    like_status: LikeStatus,
    progress_frac: f32,
) -> MiniPlayerActions {
    let mut act = MiniPlayerActions::default();

    egui::CentralPanel::default()
        .frame(Frame::none().fill(palette.player_bar).inner_margin(Margin::same(12.0)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(t) = tex {
                    ui.add(
                        egui::Image::new(t)
                            .fit_to_exact_size(vec2(72.0, 72.0))
                            .rounding(8.0),
                    );
                } else {
                    let id = track_id.unwrap_or("mini");
                    let (rect, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 8.0, theme::placeholder_color(id));
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "♪",
                        egui::FontId::proportional(24.0),
                        palette.text_muted,
                    );
                }

                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(if title.is_empty() {
                                    "Eigen"
                                } else {
                                    title
                                })
                                .size(14.5)
                                .strong(),
                            )
                            .truncate(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Expandir").clicked() {
                                act.exit_mini = true;
                            }
                        });
                    });
                    ui.add(
                        egui::Label::new(
                            RichText::new(if artist.is_empty() {
                                "Sin pista activa"
                            } else {
                                artist
                            })
                            .size(12.0)
                            .color(palette.text_muted),
                        )
                        .truncate(),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if icons::icon_button(ui, Icon::Prev, 14.0, palette.text_secondary, true)
                            .clicked()
                        {
                            act.prev = true;
                        }
                        let icon = if is_playing { Icon::Pause } else { Icon::Play };
                        let (pr, presp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                        ui.painter().circle_filled(pr.center(), 15.0, Color32::WHITE);
                        icons::draw_icon(
                            ui.painter(),
                            Rect::from_center_size(pr.center(), vec2(13.0, 13.0)),
                            icon,
                            Color32::BLACK,
                        );
                        if presp.clicked() {
                            act.toggle_play = true;
                        }
                        if icons::icon_button(ui, Icon::Next, 14.0, palette.text_secondary, true)
                            .clicked()
                        {
                            act.next = true;
                        }
                        let liked = like_status == LikeStatus::Like;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(if liked { "♥" } else { "♡" }).color(if liked {
                                        palette.ytm_red
                                    } else {
                                        palette.text_secondary
                                    }),
                                )
                                .fill(Color32::TRANSPARENT),
                            )
                            .clicked()
                        {
                            act.toggle_like = true;
                        }
                    });
                });
            });

            ui.add_space(8.0);
            let (rect, resp) =
                ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::click_and_drag());
            let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 3.0));
            ui.painter()
                .rect_filled(track, 2.0, Color32::from_white_alpha(45));
            let fill_w = track.width() * progress_frac.clamp(0.0, 1.0);
            ui.painter().rect_filled(
                Rect::from_min_size(track.min, vec2(fill_w, 3.0)),
                2.0,
                palette.ytm_red,
            );
            if resp.hovered() || resp.dragged() {
                ui.painter().circle_filled(
                    pos2(track.left() + fill_w, track.center().y),
                    5.0,
                    palette.ytm_red,
                );
            }
            if resp.clicked() || resp.dragged() {
                if let Some(pt) = resp.interact_pointer_pos() {
                    act.seek_frac = Some(((pt.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
                }
            }
        });

    act
}
