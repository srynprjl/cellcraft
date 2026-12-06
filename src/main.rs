//! CellCraft — a native, Jupyter-compatible notebook application.

use cellcraft::{app, utils};
use egui::ViewportBuilder;

fn main() -> eframe::Result<()> {
    utils::init_tracing();

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1280.0, 840.0])
            .with_min_inner_size([760.0, 520.0])
            .with_title("CellCraft"),
        ..Default::default()
    };

    eframe::run_native(
        "CellCraft",
        options,
        Box::new(|cc| {
            // SVG icons and notebook images are drawn through egui_extras' loaders.
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(app::App::new(cc)))
        }),
    )
}
