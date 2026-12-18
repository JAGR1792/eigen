//! Vista de Plugins nativos estilo Pear Desktop (SponsorBlock, Discord RPC, Scrobbler,
//! Descargador, Remote API v1 + Web UI, Notificaciones y Atajos).

use egui::{Button, Frame, RichText, Rounding, Slider, Stroke, TextEdit, Ui};

use crate::config::AppConfig;
use crate::plugins::scrobbler::ScrobbleSecrets;
use crate::plugins::{downloader, sponsorblock};
use crate::remote;
use crate::ui::theme::Palette;

#[derive(Default)]
pub struct PluginsActions {
    pub config_changed: bool,
    pub discord_changed: bool,
    pub save_scrobbler_secrets: bool,
    pub toggle_remote_server: bool,
    pub restart_remote_server: bool,
    pub toggle_tuna_server: bool,
    pub always_on_top_changed: bool,
    pub open_download_dir: bool,
}

pub fn render_plugins_view(
    ui: &mut Ui,
    config: &mut AppConfig,
    scrobble_secrets: &mut ScrobbleSecrets,
    remote_status: &str,
    remote_port: Option<u16>,
    palette: Palette,
) -> PluginsActions {
    let mut act = PluginsActions::default();

    ui.vertical_centered(|ui| {
        ui.set_max_width(720.0);
        ui.label(RichText::new("Plugins nativos").size(24.0).strong());
        ui.label(
            RichText::new("Capacidades de Pear Desktop portadas a Rust puro, sin Electron ni extensiones externas.")
                .size(12.5)
                .color(palette.text_muted),
        );
        ui.add_space(12.0);

        // SponsorBlock
        card(ui, palette, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("SponsorBlock").size(16.0).strong());
                if ui.checkbox(&mut config.sponsorblock.enabled, "Activo").changed() {
                    act.config_changed = true;
                }
            });
            ui.label(
                RichText::new("Omite intros, outros y pausas no musicales usando la API de SponsorBlock.")
                    .size(12.0)
                    .color(palette.text_muted),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for cat in [
                    "music_offtopic",
                    "sponsor",
                    "intro",
                    "outro",
                    "selfpromo",
                    "interaction",
                ] {
                    let mut present = config.sponsorblock.categories.iter().any(|c| c == cat);
                    if ui
                        .checkbox(&mut present, sponsorblock::category_label(cat))
                        .changed()
                    {
                        if present {
                            config.sponsorblock.categories.push(cat.to_string());
                        } else {
                            config.sponsorblock.categories.retain(|c| c != cat);
                        }
                        act.config_changed = true;
                    }
                }
            });
        });

        ui.add_space(10.0);
        // Discord Rich Presence
        card(ui, palette, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Discord Rich Presence").size(16.0).strong());
                if ui.checkbox(&mut config.discord.enabled, "Activo").changed() {
                    act.config_changed = true;
                    act.discord_changed = true;
                }
            });
            ui.label(
                RichText::new("Publica tu estado «Escuchando» directamente vía socket IPC local de Discord.")
                    .size(12.0)
                    .color(palette.text_muted),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Client ID:");
                if ui
                    .add(TextEdit::singleline(&mut config.discord.client_id).desired_width(220.0))
                    .changed()
                {
                    act.config_changed = true;
                    act.discord_changed = true;
                }
            });
            if ui
                .checkbox(&mut config.discord.hide_on_pause, "Limpiar actividad al pausar")
                .changed()
            {
                act.config_changed = true;
            }
        });

        ui.add_space(10.0);
        // Scrobbler
        card(ui, palette, |ui| {
            ui.label(RichText::new("Scrobbler (ListenBrainz y Last.fm)").size(16.0).strong());
            ui.label(
                RichText::new("Los tokens y secretos se guardan en el llavero seguro del SO (keyring), nunca en config.json.")
                    .size(12.0)
                    .color(palette.text_muted),
            );
            ui.add_space(6.0);
            if ui
                .add(Slider::new(&mut config.scrobbler.scrobble_percent, 25..=95).text("Porcentaje para scrobble (%)"))
                .changed()
            {
                act.config_changed = true;
            }
            ui.separator();
            if ui
                .checkbox(&mut config.scrobbler.listenbrainz_enabled, "ListenBrainz")
                .changed()
            {
                act.config_changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Token LB:");
                ui.add(
                    TextEdit::singleline(&mut scrobble_secrets.listenbrainz_token)
                        .password(true)
                        .desired_width(280.0),
                );
            });
            ui.separator();
            if ui
                .checkbox(&mut config.scrobbler.lastfm_enabled, "Last.fm")
                .changed()
            {
                act.config_changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("API Key:");
                if ui
                    .add(TextEdit::singleline(&mut config.scrobbler.lastfm_api_key).desired_width(260.0))
                    .changed()
                {
                    act.config_changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("API Secret:");
                ui.add(
                    TextEdit::singleline(&mut scrobble_secrets.lastfm_api_secret)
                        .password(true)
                        .desired_width(260.0),
                );
            });
            ui.horizontal(|ui| {
                ui.label("Session Key:");
                ui.add(
                    TextEdit::singleline(&mut scrobble_secrets.lastfm_session_key)
                        .password(true)
                        .desired_width(260.0),
                );
            });
            ui.add_space(4.0);
            if ui.button("Guardar credenciales en llavero").clicked() {
                act.save_scrobbler_secrets = true;
            }
        });

        ui.add_space(10.0);
        // Descargador
        card(ui, palette, |ui| {
            ui.label(RichText::new("Descargador offline").size(16.0).strong());
            let resolved = downloader::resolve_download_dir(&config.download_dir);
            ui.label(
                RichText::new(format!("Carpeta efectiva: {}", resolved.display()))
                    .size(12.0)
                    .color(palette.text_muted),
            );
            ui.horizontal(|ui| {
                ui.label("Ruta personalizada:");
                if ui
                    .add(
                        TextEdit::singleline(&mut config.download_dir)
                            .hint_text("Vacío = ~/Music/Eigen")
                            .desired_width(300.0),
                    )
                    .changed()
                {
                    act.config_changed = true;
                }
                if ui.button("Abrir carpeta").clicked() {
                    act.open_download_dir = true;
                }
            });
        });

        ui.add_space(10.0);
        // Remote API v1 + Web UI
        card(ui, palette, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Control Remoto API v1 y Web UI").size(16.0).strong());
                if ui
                    .checkbox(&mut config.remote_api_enabled, "Activo")
                    .changed()
                {
                    act.config_changed = true;
                    act.toggle_remote_server = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Puerto:");
                if ui
                    .add(egui::DragValue::new(&mut config.remote_api_port).range(1024..=65535))
                    .changed()
                {
                    act.config_changed = true;
                }
                ui.label("Token Bearer (opcional):");
                if ui
                    .add(
                        TextEdit::singleline(&mut config.remote_api_token)
                            .password(true)
                            .desired_width(160.0),
                    )
                    .changed()
                {
                    act.config_changed = true;
                }
            });
            if ui
                .checkbox(&mut config.remote_allow_lan, "Permitir acceso LAN (0.0.0.0)")
                .changed()
            {
                act.config_changed = true;
                act.restart_remote_server = true;
            }
            if ui
                .checkbox(&mut config.tuna_obs_enabled, "Servidor OBS Tuna (127.0.0.1:1608)")
                .changed()
            {
                act.config_changed = true;
                act.toggle_tuna_server = true;
            }
            ui.label(
                RichText::new("Endpoints: REST /api/v1/* · SSE /api/v1/events · WebSocket /api/v1/ws")
                    .size(11.5)
                    .color(palette.text_muted),
            );
            if !remote_status.is_empty() {
                ui.label(RichText::new(remote_status).size(12.0).color(palette.text_muted));
            }
            if let Some(port) = remote_port {
                let ip = remote::local_lan_ip()
                    .map(|ip| ip.to_string())
                    .unwrap_or_else(|| "127.0.0.1".into());
                let url = format!("http://{ip}:{port}/");
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Mando web: {url}")).size(12.5));
                    if ui.add(Button::new("Abrir").small()).clicked() {
                        let _ = open::that(&url);
                    }
                });
            }
        });

        ui.add_space(10.0);
        // Sistema y Comportamiento
        card(ui, palette, |ui| {
            ui.label(RichText::new("Sistema y reproducción").size(16.0).strong());
            act.config_changed |= ui
                .checkbox(&mut config.desktop_notifications, "Notificaciones de escritorio")
                .changed();
            act.config_changed |= ui
                .checkbox(&mut config.autoplay_radio, "Auto-radio al finalizar la cola")
                .changed();
            act.config_changed |= ui
                .checkbox(&mut config.skip_disliked, "Saltar automáticamente canciones con «No me gusta»")
                .changed();
            act.config_changed |= ui
                .checkbox(&mut config.resume_on_startup, "Restaurar cola y posición al iniciar")
                .changed();
            if ui
                .checkbox(&mut config.always_on_top, "Ventana siempre visible (always-on-top)")
                .changed()
            {
                act.config_changed = true;
                act.always_on_top_changed = true;
            }
        });

        ui.add_space(10.0);
        // Atajos de teclado
        card(ui, palette, |ui| {
            ui.label(RichText::new("Atajos de teclado").size(16.0).strong());
            ui.add_space(4.0);
            for (k, desc) in [
                ("Espacio / K", "Reproducir / Pausar"),
                ("J / ←  ·  L / →", "Retroceder / Adelantar 10 s"),
                ("N / P", "Siguiente / Anterior pista"),
                ("↑ / ↓", "Subir / Bajar volumen 5 %"),
                ("M", "Silenciar / Activar sonido"),
                ("S / R", "Alternar aleatorio / Repetir"),
                ("F", "Abrir/cerrar reproductor expandido"),
                ("Q", "Mostrar/ocultar panel de cola y letra"),
                ("Ctrl+Shift+M", "Alternar mini-reproductor"),
                ("Ctrl+K / /", "Enfocar barra de búsqueda"),
                ("F12 / Ctrl+Shift+I", "Abrir/cerrar egui DevTools"),
                ("Esc", "Cerrar vista expandida o modales"),
            ] {
                ui.horizontal(|ui| {
                    ui.set_min_width(140.0);
                    ui.label(RichText::new(k).strong().color(palette.ytm_red).size(12.5));
                    ui.label(RichText::new(desc).color(palette.text_secondary).size(12.5));
                });
            }
        });
    });

    act
}

fn card(ui: &mut Ui, palette: Palette, add: impl FnOnce(&mut Ui)) {
    Frame::none()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0_f32, palette.hairline))
        .rounding(Rounding::same(12.0))
        .inner_margin(16.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}
