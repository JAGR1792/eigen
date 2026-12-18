//! Punto de entrada de Eigen (eframe + egui sobre glow).

use eframe::egui::{IconData, Pos2, Vec2};
use eigen::config;
use eigen::platform;
use eigen::ui::app::PearRustApp;

fn load_app_icon() -> Option<IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--debug-log") {
        platform::init_debug_log();
    }
    let allow_multiple = args.iter().any(|a| a == "--allow-multiple");
    let _instance_guard = if allow_multiple {
        None
    } else {
        match platform::acquire_single_instance_lock() {
            Some(g) => Some(g),
            None => {
                eprintln!("Eigen ya está en ejecución (usa --allow-multiple para abrir otra instancia).");
                return Ok(());
            }
        }
    };

    let cfg = config::load_config();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Eigen — YouTube Music")
        .with_inner_size(Vec2::new(
            cfg.window_size[0].max(820.0),
            cfg.window_size[1].max(560.0),
        ))
        .with_min_inner_size(Vec2::new(820.0, 560.0))
        .with_maximized(cfg.window_maximized);
    if let Some([x, y]) = cfg.window_pos {
        viewport = viewport.with_position(Pos2::new(x, y));
    }
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "eigen",
        options,
        Box::new(|cc| Ok(Box::new(PearRustApp::new(cc)))),
    )
}
