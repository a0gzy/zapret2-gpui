#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! zapret2 window on gpui.
//!
//! It is built next to the egui window (`src/native`) and shares the whole
//! backend with it: the service client, the watchdog, auto-tune and the
//! config generator know nothing about the toolkit and are included from
//! `src/native` as they are.
//!
//! Startup order matters:
//! 1. a running copy is asked to show its window, and this one exits
//!    (no UAC prompt for a second launch);
//! 2. otherwise the process elevates itself (the engine driver needs
//!    administrator rights) and the elevated copy starts again from 1;
//! 3. the elevated copy becomes the running one and opens the window.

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

#[path = "../native/backend.rs"]
#[allow(dead_code, unused_imports)]
mod backend;
#[path = "../native/config_test.rs"]
#[allow(dead_code)]
mod config_test;
#[path = "../native/icons.rs"]
mod icons;
#[path = "../native/repaint.rs"]
mod repaint;
#[path = "../native/site_groups.rs"]
#[allow(dead_code)]
mod site_groups;
#[path = "../native/strategy_grid.rs"]
#[allow(dead_code)]
mod strategy_grid;
#[path = "../native/strategy_mix.rs"]
#[allow(dead_code)]
mod strategy_mix;
#[path = "../native/tuning.rs"]
#[allow(dead_code)]
mod tuning;

mod guide;
mod instance;
mod pages;
mod shell;
mod theme;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::prelude::*;
use gpui_kit::{px, size, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    if has("--version") {
        println!("zapret2 {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Update helper: a temp copy of the new exe swaps the install folder
    // and starts the new version. It must run before anything else: no
    // window, no single-instance logic.
    if let Some(pos) = args.iter().position(|arg| arg == "--apply-update") {
        let code = match args.get(pos + 1) {
            Some(plan) => platform::updater::run_update_helper(std::path::Path::new(plan)),
            None => 1,
        };
        std::process::exit(code);
    }
    // `--preview`: draw the window without talking to the service, for
    // layout checks. No probes, no watchdog, no tray, nothing is started.
    // `--ui-only`: the same idle backend, but with the real window
    // plumbing (single instance, tray, hide on close) and no elevation.
    let ui_only = has("--ui-only");
    let preview = has("--preview") || ui_only;
    let plumbing = !has("--preview");
    // The logon task passes --autostart: start hidden in the tray and
    // switch the bypass on with the last used strategy.
    let autostart = has("--autostart") || has("--minimized");
    let page = args
        .iter()
        .position(|arg| arg == "--page")
        .and_then(|at| args.get(at + 1))
        .and_then(|name| shell::Page::from_arg(name))
        .unwrap_or(shell::Page::Home);
    // `--tab 2`: inner tab of that screen, for layout checks.
    let tab = args
        .iter()
        .position(|arg| arg == "--tab")
        .and_then(|at| args.get(at + 1))
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);

    // The backend marks the UI dirty from its own threads; the window
    // picks the mark up on its next tick (see `shell::Shell::new`).
    let dirty = Arc::new(AtomicBool::new(true));

    if plumbing {
        if instance::hand_over_to_running_copy() {
            return;
        }
        // `--no-elevate` keeps a development run unelevated.
        if !ui_only && !has("--no-elevate") && !platform::is_elevated().unwrap_or(false) {
            // On success the elevated copy takes over and this one exits
            // inside the call. A refused prompt leaves the window usable
            // for everything that does not need the driver.
            let _ = platform::relaunch_elevated();
        }
        let shown = dirty.clone();
        if !instance::become_running_copy(move || shown.store(true, Ordering::Release)) {
            // Another copy won the race between the checks above.
            instance::hand_over_to_running_copy();
            return;
        }
    }

    if !preview {
        // A failed update may have left user lists only in the backup.
        platform::updater::rescue_user_lists_at_startup();
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("initialize background runtime");
    let core = {
        let dirty = dirty.clone();
        backend::Core::new(repaint::Repaint::new(move || {
            dirty.store(true, Ordering::Release);
        }))
    };
    core.launch(runtime.handle(), autostart && !preview, !preview);

    let handle = runtime.handle().clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let settings = platform::settings::load_settings();
            theme::apply(settings.accent_color.as_deref(), cx);

            let bounds = Bounds::centered(None, size(px(1160.0), px(780.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.0), px(620.0))),
                // The title is not drawn (the app paints its own title
                // bar); Windows still shows it on the taskbar.
                titlebar: Some(TitlebarOptions {
                    title: Some("zapret2".into()),
                    ..TitleBar::title_bar_options()
                }),
                show: !autostart || preview,
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| shell::Shell::new(core, handle, dirty, page, tab, preview, plumbing, window, cx))
            })
            .expect("open the main window");
            if !autostart || preview {
                cx.activate(true);
            }
        });
    // Background tasks must not keep the process alive after the window.
    runtime.shutdown_timeout(Duration::from_secs(2));
}
