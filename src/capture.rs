//! Scripted screenshot to check the UI (debug builds only).
//!
//! `SWARMHOLLER_GUI_CAPTURE=/tmp/x.ppm SWARMHOLLER_GUI_SCRIPT='author=Le Guin;lang=french'`
//! runs a search, waits for the result, saves the window and quits.

use std::sync::Arc;

use eframe::egui;

pub struct Capture {
    pub path: String,
    pub script: Vec<(String, String)>,
    pub applied: bool,
    pub settle: u32,
    pub sent: bool,
    /// Row whose hover preview is forced open (no pointer in captures).
    pub hover_row: Option<usize>,
}

impl Capture {
    pub fn from_env() -> Option<Self> {
        let path = std::env::var("SWARMHOLLER_GUI_CAPTURE").ok()?;
        let script = std::env::var("SWARMHOLLER_GUI_SCRIPT")
            .unwrap_or_default()
            .split(';')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        Some(Self { path, script, applied: false, settle: 0, sent: false, hover_row: None })
    }

    pub fn shoot(&mut self, ctx: &egui::Context) {
        if self.sent {
            return;
        }
        self.sent = true;
        let path = self.path.clone();
        let ctx2 = ctx.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
            move |image: Arc<egui::ColorImage>| {
                let [w, h] = image.resolution();
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                for p in image.pixels() {
                    out.extend_from_slice(&[p.r(), p.g(), p.b()]);
                }
                let _ = std::fs::write(&path, out);
                ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx2.request_repaint();
            },
        )));
        ctx.request_repaint();
    }
}
