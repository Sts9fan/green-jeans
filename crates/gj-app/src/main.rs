//! Green Jeans desktop app.
//!
//! `green-jeans [WORKSPACE] [--program-data DIR] [--method PATH] [--step N]
//! [--screenshot OUT.bmp]`: open a workspace (and a method and step) at start;
//! `--screenshot` saves an image of the window and closes, for checking the UI.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod app;
mod model;

/// What to open at start, from the command line.
#[derive(Default)]
pub struct Start {
    pub workspace: Option<String>,
    pub program_data: Option<String>,
    pub method: Option<String>,
    pub step: Option<usize>,
    pub screenshot: Option<std::path::PathBuf>,
}

fn parse_args() -> Start {
    let mut s = Start::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--program-data" => s.program_data = args.next(),
            "--method" => s.method = args.next(),
            "--step" => s.step = args.next().and_then(|n| n.parse().ok()),
            "--screenshot" => s.screenshot = args.next().map(Into::into),
            _ => s.workspace = Some(a),
        }
    }
    s
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Green Jeans")
            .with_inner_size([1400.0, 860.0]),
        ..Default::default()
    };
    let start = parse_args();
    eframe::run_native(
        "Green Jeans",
        options,
        Box::new(move |_cc| Ok(Box::new(app::GreenJeans::new(start)))),
    )
}
