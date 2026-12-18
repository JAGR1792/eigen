//! Vista de Ecualizador de 10 bandas y procesamiento DSP de audio (GStreamer).

use egui::{vec2, Button, Frame, RichText, Rounding, Slider, Stroke, Ui};

use crate::config::{AppConfig, EqPreset};
use crate::player::EQ_FREQUENCIES;
use crate::ui::theme::Palette;
use crate::ui::visualizer::VisualizerState;

#[derive(Default)]
pub struct EqualizerActions {
    pub config_changed: bool,
    pub eq_changed: bool,
    pub compressor_changed: bool,
    pub rate_changed: bool,
    pub volume_changed: bool,
}

pub fn render_equalizer_view(
    ui: &mut Ui,
    config: &mut AppConfig,
    palette: Palette,
    visualizer: &VisualizerState,
    dsp_status: (bool, bool, bool),
) -> EqualizerActions {
    let mut act = EqualizerActions::default();

    ui.vertical_centered(|ui| {
        ui.set_max_width(780.0);
        ui.label(RichText::new("Ecualizador y Audio DSP").size(24.0).strong());
        ui.label(
            RichText::new(format!(
                "Plugins GStreamer activos — EQ: {} · Compresor: {} · Scaletempo: {}",
                if dsp_status.0 { "sí" } else { "no" },
                if dsp_status.1 { "sí" } else { "no" },
                if dsp_status.2 { "sí" } else { "no" },
            ))
            .size(12.0)
            .color(palette.text_muted),
        );
        ui.add_space(12.0);

        Frame::none()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0_f32, palette.hairline))
            .rounding(Rounding::same(12.0))
            .inner_margin(18.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut config.equalizer.enabled, "Activar ecualizador de 10 bandas")
                        .changed()
                    {
                        act.config_changed = true;
                        act.eq_changed = true;
                    }
                    ui.add_space(12.0);
                    egui::ComboBox::from_id_salt("eq_preset")
                        .selected_text(config.equalizer.preset.label())
                        .show_ui(ui, |ui| {
                            for preset in EqPreset::ALL {
                                if ui
                                    .selectable_value(
                                        &mut config.equalizer.preset,
                                        preset,
                                        preset.label(),
                                    )
                                    .changed()
                                {
                                    if preset != EqPreset::Custom {
                                        config.equalizer.bands = preset.gains();
                                    }
                                    act.config_changed = true;
                                    act.eq_changed = true;
                                }
                            }
                        });
                    if ui.button("Restablecer").clicked() {
                        config.equalizer.preset = EqPreset::Flat;
                        config.equalizer.bands = [0.0; 10];
                        act.config_changed = true;
                        act.eq_changed = true;
                    }
                });

                ui.add_space(14.0);
                ui.columns(10, |cols| {
                    for i in 0..10 {
                        let col_ui = &mut cols[i];
                        col_ui.vertical_centered(|ui| {
                            let val = config.equalizer.bands[i];
                            ui.label(
                                RichText::new(format!("{val:+.0}"))
                                    .size(11.0)
                                    .color(palette.text_secondary),
                            );
                            let slider = Slider::new(&mut config.equalizer.bands[i], -12.0..=12.0)
                                .vertical()
                                .show_value(false)
                                .step_by(0.5);
                            if ui.add_enabled(config.equalizer.enabled, slider).changed() {
                                config.equalizer.preset = EqPreset::Custom;
                                act.config_changed = true;
                                act.eq_changed = true;
                            }
                            ui.label(
                                RichText::new(EQ_FREQUENCIES[i])
                                    .size(10.5)
                                    .color(palette.text_muted),
                            );
                        });
                    }
                });
            });

        ui.add_space(12.0);
        Frame::none()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0_f32, palette.hairline))
            .rounding(Rounding::same(12.0))
            .inner_margin(18.0)
            .show(ui, |ui| {
                ui.label(RichText::new("Procesamiento de audio").size(16.0).strong());
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label("Velocidad de reproducción:");
                    if ui
                        .add(Slider::new(&mut config.playback_rate, 0.5..=2.0).suffix("x").step_by(0.05))
                        .changed()
                    {
                        act.config_changed = true;
                        act.rate_changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    for preset in [0.75, 1.0, 1.25, 1.5, 2.0] {
                        let active = (config.playback_rate - preset).abs() < 0.01;
                        if ui
                            .add(
                                Button::new(RichText::new(format!("{preset:.2}x")).size(12.0))
                                    .fill(if active { palette.ytm_red } else { palette.pill })
                                    .rounding(Rounding::same(8.0)),
                            )
                            .clicked()
                        {
                            config.playback_rate = preset;
                            act.config_changed = true;
                            act.rate_changed = true;
                        }
                    }
                });

                ui.add_space(8.0);
                if ui
                    .checkbox(
                        &mut config.audio_compressor,
                        "Compresor dinámico (audio-compressor / soft-knee)",
                    )
                    .changed()
                {
                    act.config_changed = true;
                    act.compressor_changed = true;
                }
                if ui
                    .checkbox(
                        &mut config.exponential_volume,
                        "Curva de volumen exponencial (exponential-volume)",
                    )
                    .changed()
                {
                    act.config_changed = true;
                    act.volume_changed = true;
                }
                if ui
                    .checkbox(&mut config.skip_silences, "Saltar silencios (skip-silences)")
                    .changed()
                {
                    act.config_changed = true;
                }
                if config.skip_silences {
                    ui.horizontal(|ui| {
                        ui.label("Umbral RMS:");
                        if ui
                            .add(Slider::new(&mut config.silence_threshold_db, -60.0..=-25.0).suffix(" dB"))
                            .changed()
                        {
                            act.config_changed = true;
                        }
                    });
                }
                if ui
                    .add(Slider::new(&mut config.crossfade_secs, 0.0..=10.0).text("Crossfade / Fade suave (s)"))
                    .changed()
                {
                    act.config_changed = true;
                }
                if ui
                    .checkbox(&mut config.visualizer_enabled, "Visualizador de espectro FFT")
                    .changed()
                {
                    act.config_changed = true;
                }
                if config.visualizer_enabled {
                    ui.add_space(10.0);
                    let w = ui.available_width().max(240.0);
                    visualizer.render_spectrum(ui, vec2(w, 84.0), palette.ytm_red);
                }
            });
    });

    act
}
