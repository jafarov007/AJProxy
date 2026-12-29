mod access;
mod app;
mod browser;
mod capture;
mod changes;
mod codec;
mod comparer;
mod crawler;
mod extensions;
mod extract;
mod graphql;
mod grpc;
mod har;
mod insight;
mod intruder;
mod lang;
mod models;
mod net;
mod openapi;
mod probe;
mod problems;
mod proxy;
mod repeater;
mod scanner;
mod session;
mod storage;
mod targets;
#[cfg(test)]
// Some scenarios need the programs of Linux.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod testing;
mod theme;
mod ui;
mod wake;

use app::AJProxyApp;
use eframe::NativeOptions;
use egui::Vec2;

/// Whether to use the words for Linux. Pictures of the pages do so on every
/// system, since they are compared.
fn looks_like_linux() -> bool {
    #[cfg(test)]
    if testing::draws_pages() {
        return true;
    }
    cfg!(target_os = "linux")
}

fn main() -> eframe::Result<()> {
    #[cfg(feature = "built-in-browser")]
    let args: Vec<String> = std::env::args().collect();
    // The built-in browser is this program, started again.
    #[cfg(feature = "built-in-browser")]
    if let [_, mode, host, port, url] = args.as_slice() {
        if mode == "--internal-browser" {
            let proxy = browser::Proxy::new(host, port.parse().unwrap_or(8080));
            if let Err(error) = browser::window::run(&proxy, url) {
                eprintln!("[AJProxy] The browser window could not be opened: {error}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }

    problems::watch_for_crashes();
    if let Err(error) = proxy::cert::authority() {
        problems::tell("The CA certificate is not usable", error);
    }

    let options = NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AJProxy")
            .with_icon(app_icon())
            .with_inner_size(Vec2::new(1440.0, 900.0))
            .with_min_inner_size(Vec2::new(1180.0, 680.0)),
        ..Default::default()
    };

    eframe::run_native(
        "AJProxy",
        options,
        Box::new(|cc| {
            // Enable image loading for egui_extras
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Box::new(AJProxyApp::new(&cc.egui_ctx))
        }),
    )
}

fn app_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/logo/app.png")).unwrap_or_default()
}
