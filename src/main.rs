//! Swarmholler — native French-language desktop UI for offline search.

mod app;
mod bridge;
#[cfg(debug_assertions)]
mod capture;
mod catalog;
mod covers;
mod lang;
mod steps;
mod transfers;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Swarmholler — bibliothèque locale")
            .with_app_id("swarmholler-gui")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "swarmholler-gui",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
