#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// The GUI and service compile the same backend modules. The native entry
// point uses their client-facing API, while the service owns the engine.
#[path = "../engine/mod.rs"]
#[allow(dead_code)]
mod engine;
#[path = "../platform/mod.rs"]
#[allow(dead_code)]
mod platform;
#[path = "../svc_client.rs"]
#[allow(dead_code)]
mod svc_client;
#[path = "../svc_ipc.rs"]
#[allow(dead_code)]
mod svc_ipc;

mod app;
mod backend;
mod dialogs;
mod icons;
mod jobs;
mod pages;
mod payload;
mod repaint;
mod shot;
// The editing half is used by the gpui window only.
#[allow(dead_code)]
mod site_groups;
mod strategy_grid;
mod strategy_mix;
mod theme;
mod tuning;
mod window;

// Stable paths for the UI modules: `crate::native::app`, ...
mod native {
    pub(crate) use super::{app, backend, icons, jobs, repaint, strategy_grid, strategy_mix, theme, window};
}

use eframe::egui;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version") {
        println!("zapret2-egui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // Update helper: a temp copy of the new exe swaps the install folder.
    #[cfg(windows)]
    if let Some(pos) = args.iter().position(|a| a == "--apply-update") {
        let code = match args.get(pos + 1) {
            Some(plan) => platform::updater::run_update_helper(std::path::Path::new(plan)),
            None => 1,
        };
        std::process::exit(code);
    }
    // The logon task passes --autostart: start hidden in the tray and
    // switch the bypass on with the last used strategy.
    let autostart = args.iter().any(|a| a == "--autostart" || a == "--minimized");

    let tour = shot::Tour::from_args(&args);
    #[cfg(windows)]
    if tour.is_none()
        && !args.iter().any(|a| a == "--unpack")
        && !native::window::claim_single_instance()
    {
        return Ok(());
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("initialize background runtime");
    if tour.is_none() {
        payload::ensure_unpacked(&runtime);
        // A failed update may have left user lists only in the backup.
        #[cfg(windows)]
        platform::updater::rescue_user_lists_at_startup();
    }
    // `--unpack`: only unpack the embedded engine files, then exit.
    if args.iter().any(|a| a == "--unpack") {
        return match payload::startup_notice() {
            Some(Err(error)) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
            Some(Ok(text)) => {
                println!("{text}");
                Ok(())
            }
            None => Ok(()),
        };
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../icons/32x32.png"))
        .expect("embedded zapret2 icon");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("zapret2")
            // `--tour-tall`: a taller window, so long pages fit a tour shot.
            .with_inner_size([1120.0, if tour.is_some() && args.iter().any(|a| a == "--tour-tall") { 1400.0 } else { 760.0 }])
            .with_min_inner_size([900.0, 600.0])
            .with_visible(!autostart || tour.is_some() || cfg!(not(windows)))
            .with_icon(icon),
        centered: true,
        ..Default::default()
    };
    let handle = runtime.handle().clone();
    eframe::run_native(
        "zapret2",
        options,
        Box::new(move |cc| Ok(Box::new(native::app::NativeApp::new(cc, &handle, autostart, tour)))),
    )
}
