//! Punto de entrada de Eigen (eframe + egui sobre glow).

use eframe::egui::Vec2;
use eigen::ui::app::PearRustApp;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Eigen — YouTube Music")
            .with_inner_size(Vec2::new(1240.0, 780.0))
            .with_min_inner_size(Vec2::new(820.0, 560.0)),
        ..Default::default()
    };

    eframe::run_native(
        "eigen",
        options,
        Box::new(|cc| Ok(Box::new(PearRustApp::new(cc)))),
    )
}
