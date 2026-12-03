use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Margin, RichText, Stroke, Vec2};

use super::backend::{Core, Link, NoticeKind, Snapshot};
use super::dialogs::{AutoTuneDialog, ClassifierDialog};
use super::jobs::{Job, Rt};
use super::pages::{self, Page};
use super::theme::{self, BORDER, GOOD, SIDEBAR, TEXT, TEXT_2, TEXT_3, WARN};
use crate::engine::SupervisorState;
use crate::platform::process::{discover_strategies, LuaStrategy};
use crate::platform::settings::{self, AppSettings, SplitTunnelMode};

/// State shared by every page for the current frame.
pub struct Shared {
    pub rt: Rt,
    pub snap: Snapshot,
    pub settings: AppSettings,
    pub strategies: Vec<LuaStrategy>,
    pub elevated: bool,
    /// `--screenshot-tour`: pages hide personal data (running programs).
    pub screenshot_mode: bool,
    toasts: Vec<Toast>,
    pub nav: Option<Page>,
    pub classify: Option<(String, String)>,
    reload_settings: bool,
    reload_strategies: bool,
}

impl Shared {
    pub fn ok(&mut self, text: impl Into<String>) {
        self.toast(NoticeKind::Success, text.into());
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.toast(NoticeKind::Info, text.into());
    }

    pub fn err(&mut self, text: impl Into<String>) {
        self.toast(NoticeKind::Error, text.into());
    }

    fn toast(&mut self, kind: NoticeKind, text: String) {
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast {
            kind,
            text,
            born: Instant::now(),
        });
    }

    /// Persists a settings change and refreshes the cached copy.
    pub fn update_settings(&mut self, change: impl FnOnce(&mut AppSettings)) -> bool {
        match settings::update_settings(change) {
            Ok(()) => {
                self.settings = settings::load_settings();
                true
            }
            Err(error) => {
                self.err(error);
                false
            }
        }
    }

    pub fn reload_settings(&mut self) {
        self.reload_settings = true;
    }

    pub fn reload_strategies(&mut self) {
        self.reload_strategies = true;
    }

    pub fn strategy_name(&self, id: &str) -> String {
        self.strategies
            .iter()
            .find(|s| s.id == id)
            .map_or_else(|| id.to_owned(), |s| s.name.clone())
    }

    /// Starts the engine on a strategy (None = the last used one).
    pub fn start(&mut self, strategy: Option<String>) {
        let core = self.rt.core.clone();
        self.rt.spawn(async move {
            if let Err(error) = core.start(strategy).await {
                core.notify(NoticeKind::Error, error);
            }
        });
    }

    pub fn stop(&mut self) {
        let core = self.rt.core.clone();
        self.rt.spawn(async move {
            if let Err(error) = core.stop().await {
                core.notify(NoticeKind::Error, error);
            }
        });
    }

    /// Restarts a running engine so a start-time setting takes effect.
    pub fn restart_for_setting(&mut self) {
        if !self.snap.link.running() {
            return;
        }
        let core = self.rt.core.clone();
        self.rt.spawn(async move {
            match core.restart_if_running().await {
                Ok(true) => core.notify(NoticeKind::Info, "Обход перезапущен с новыми настройками"),
                Ok(false) => {}
                Err(error) => core.notify(NoticeKind::Error, error),
            }
        });
    }

    pub fn start_autotune(&mut self) {
        let handle = self.rt.handle.clone();
        self.rt.core.start_autotune(&handle);
    }

    pub fn start_generator(&mut self) {
        let handle = self.rt.handle.clone();
        self.rt.core.start_generator(&handle);
    }
}

struct Toast {
    kind: NoticeKind,
    text: String,
    born: Instant,
}

pub(super) struct NativeApp {
    shared: Shared,
    page: Page,
    pages: pages::Pages,
    tune: AutoTuneDialog,
    classifier: ClassifierDialog,
    logo: egui::TextureHandle,
    accent: Color32,
    autostart: Option<bool>,
    autostart_job: Job<Result<bool, String>>,
    stray_job: Job<usize>,
    last_settings_reload: Instant,
    tour: Option<super::shot::Tour>,
    #[cfg(windows)]
    tray: Option<super::window::Tray>,
}

impl NativeApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        handle: &tokio::runtime::Handle,
        autostart_launch: bool,
        tour: Option<super::shot::Tour>,
    ) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let settings = settings::load_settings();
        let accent = theme::parse_accent(settings.accent_color.as_deref());
        theme::apply(&cc.egui_ctx, accent);

        let repaint = {
            let ctx = cc.egui_ctx.clone();
            super::repaint::Repaint::new(move || ctx.request_repaint())
        };
        let core = Core::new(repaint.clone());
        core.launch(handle, autostart_launch && tour.is_none(), tour.is_none());
        let rt = Rt {
            handle: handle.clone(),
            ctx: repaint,
            core,
        };
        #[cfg(windows)]
        let tray = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(window) = cc.window_handle() {
                if let RawWindowHandle::Win32(win32) = window.as_raw() {
                    super::window::set_main_window(win32.hwnd.get());
                }
            }
            let quit_rt = rt.clone();
            super::window::create_tray(rt.clone(), move || request_quit(&quit_rt))
        };

        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../icons/128x128.png"))
            .expect("project logo");
        let logo = cc.egui_ctx.load_texture(
            "zapret2-logo",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );

        let mut toasts = Vec::new();
        let strategies = match discover_strategies() {
            Ok(list) => list,
            Err(error) => {
                toasts.push(Toast {
                    kind: NoticeKind::Error,
                    text: format!("Не удалось найти стратегии: {error}"),
                    born: Instant::now(),
                });
                Vec::new()
            }
        };

        if let Some(notice) = super::payload::startup_notice() {
            let (kind, text) = match notice {
                Ok(text) => (NoticeKind::Success, text),
                Err(text) => (NoticeKind::Error, text),
            };
            toasts.push(Toast { kind, text, born: Instant::now() });
        }

        let mut autostart_job = Job::default();
        autostart_job.run_blocking(&rt, || Ok(crate::platform::autostart::is_autostart_enabled()));

        let mut app = Self {
            shared: Shared {
                rt,
                snap: Snapshot {
                    link: Link::Connecting,
                    logs: Arc::new(Vec::new()),
                    tg: None,
                    report: Default::default(),
                    probing: false,
                    watchdog: Default::default(),
                },
                settings,
                strategies,
                // The tour documents the normal state: release builds always
                // run elevated through their manifest.
                elevated: tour.is_some()
                    || !cfg!(windows)
                    || crate::platform::is_elevated().unwrap_or(false),
                screenshot_mode: tour.is_some(),
                toasts,
                nav: None,
                classify: None,
                reload_settings: false,
                reload_strategies: false,
            },
            page: Page::Home,
            pages: pages::Pages::default(),
            tune: AutoTuneDialog::default(),
            classifier: ClassifierDialog::default(),
            logo,
            accent,
            autostart: None,
            autostart_job,
            stray_job: Job::default(),
            last_settings_reload: Instant::now(),
            tour,
            #[cfg(windows)]
            tray,
        };
        app.shared.snap = app.shared.rt.core.snapshot();
        app
    }

    fn go(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.shared.settings = settings::load_settings();
        self.pages.on_enter(page, &mut self.shared);
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let state = self.shared.snap.link.state();
        egui::SidePanel::left("navigation")
            .exact_width(212.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(Margin::symmetric(12, 14)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Image::new((self.logo.id(), Vec2::splat(30.0)))
                            .corner_radius(7),
                    );
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(theme::title("zapret2", 16.0));
                        ui.label(theme::faint(format!("v{}", env!("CARGO_PKG_VERSION"))));
                    });
                });
                ui.add_space(18.0);

                let mut target = None;
                for page in Page::ALL {
                    if nav_item(ui, page.label(), self.page == page, self.accent, || {
                        (page == Page::Home).then(|| state_badge(state))
                    })
                    .clicked()
                    {
                        target = Some(page);
                    }
                }
                if let Some(page) = target {
                    self.go(page);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    let (service, color) = match &self.shared.snap.link {
                        Link::Connecting => ("Подключение…", TEXT_3),
                        Link::Offline => ("Не запущена", TEXT_3),
                        Link::Online(_) => ("Подключена", GOOD),
                        Link::Broken(_) => ("Нет ответа", theme::BAD),
                    };
                    footer_row(ui, "Служба", service, color);
                    let mode = match self.shared.settings.split_tunnel_mode {
                        SplitTunnelMode::Full => "Полный",
                        SplitTunnelMode::Strict => "Строгий",
                        SplitTunnelMode::GameMode => "Игровой",
                    };
                    footer_row(ui, "Режим", mode, TEXT_2);
                });
            });
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        if let Some(result) = self.autostart_job.take() {
            match result {
                Ok(on) => self.autostart = Some(on),
                Err(error) => self.shared.err(error),
            }
        }
        if let Some(count) = self.stray_job.take() {
            if count == 0 {
                self.shared.info("Зависших процессов не найдено");
            } else {
                self.shared.ok(format!("Завершено зависших процессов: {count}"));
            }
        }

        ui.horizontal(|ui| {
            ui.label(theme::title(self.page.title(), 22.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if theme::button_enabled(ui, !self.stray_job.busy(), "Очистить зависшие")
                    .on_hover_text("Завершить потерянные процессы winws, если программа зависла")
                    .clicked()
                {
                    let core = self.shared.rt.core.clone();
                    let rt = self.shared.rt.clone();
                    self.stray_job.run(&rt, async move {
                        let pid = core.read_link().await.status().and_then(|s| s.pid);
                        tokio::task::spawn_blocking(move || {
                            crate::platform::process::kill_stray_winws2_processes(pid)
                        })
                        .await
                        .unwrap_or(0)
                    });
                }

                if self.shared.elevated {
                    theme::pill(ui, "Администратор", GOOD)
                        .on_hover_text("Приложение запущено с правами администратора");
                } else if theme::danger(ui, true, "Нужны права администратора")
                    .on_hover_text("Перезапустить с правами администратора")
                    .clicked()
                {
                    if let Err(error) = crate::platform::relaunch_elevated() {
                        self.shared.err(error.to_string());
                    }
                }

                ui.add_space(6.0);
                let busy = self.autostart_job.busy() || self.autostart.is_none();
                let mut on = self.autostart.unwrap_or(false);
                let response = theme::toggle_enabled(ui, !busy && self.shared.elevated, &mut on)
                    .on_hover_text(if self.shared.elevated {
                        "Запускать zapret2 при входе в Windows и сразу включать обход"
                    } else {
                        "Для автозапуска нужны права администратора"
                    });
                if response.changed() {
                    self.autostart = Some(on);
                    let rt = self.shared.rt.clone();
                    self.autostart_job
                        .run_blocking(&rt, move || crate::platform::autostart::set_autostart(on));
                }
                ui.label(theme::muted("Автозапуск"));
            });
        });
        ui.add_space(14.0);
    }

    fn banners(&mut self, ui: &mut egui::Ui) {
        let update = self.shared.rt.core.update_view();
        if let Some(info) = update.info.as_ref().filter(|_| update.available()) {
            if self.page != Page::Settings {
                let mut open = false;
                theme::banner(ui, self.accent, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::strong(format!("Доступна версия {}", info.latest_version)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            open = theme::link(ui, "Подробнее и обновить").clicked();
                        });
                    });
                });
                if open {
                    self.shared.nav = Some(Page::Settings);
                }
                ui.add_space(10.0);
            }
        }
        let tune = self.shared.rt.core.tune_state();
        if tune.running && !tune.open {
            let mut show = false;
            theme::banner(ui, self.accent, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(self.accent));
                    ui.label(theme::strong(format!(
                        "Идёт автоподбор стратегии: {} из {}",
                        tune.index, tune.total
                    )));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        show = theme::link(ui, "Показать").clicked();
                    });
                });
            });
            if show {
                self.shared.rt.core.set_tune_open(true);
            }
            ui.add_space(10.0);
        }
        if let Link::Broken(error) = &self.shared.snap.link {
            theme::banner(ui, theme::BAD, |ui| {
                ui.label(theme::strong("Служба zapret2-svc не отвечает"));
                ui.label(theme::muted(error));
            });
            ui.add_space(10.0);
        }
    }

    fn toasts(&mut self, ctx: &egui::Context) {
        for notice in self.shared.rt.core.take_notices() {
            self.shared.toast(notice.kind, notice.text);
        }
        let now = Instant::now();
        self.shared.toasts.retain(|t| {
            let ttl = if t.kind == NoticeKind::Error { 9 } else { 5 };
            now.duration_since(t.born) < Duration::from_secs(ttl)
        });
        if self.shared.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        let mut dismiss = None;
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                for (i, toast) in self.shared.toasts.iter().enumerate() {
                    let color = match toast.kind {
                        NoticeKind::Success => GOOD,
                        NoticeKind::Info => self.accent,
                        NoticeKind::Error => theme::BAD,
                    };
                    let response = egui::Frame::new()
                        .fill(theme::RAISED)
                        .stroke(Stroke::new(1.0_f32, theme::wash(color, 0.5)))
                        .corner_radius(9)
                        .inner_margin(Margin::symmetric(14, 10))
                        .shadow(egui::Shadow {
                            offset: [0, 4],
                            blur: 16,
                            spread: 0,
                            color: Color32::from_black_alpha(100),
                        })
                        .show(ui, |ui| {
                            ui.set_width(350.0);
                            ui.horizontal(|ui| {
                                theme::dot(ui, color);
                                ui.add(egui::Label::new(RichText::new(&toast.text).color(TEXT)).wrap());
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if response.clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(6.0);
                }
            });
        if let Some(i) = dismiss {
            self.shared.toasts.remove(i);
        }
    }

    fn sync_tray(&mut self) {
        #[cfg(windows)]
        if let Some(tray) = &mut self.tray {
            let text = match self.shared.snap.link.state() {
                SupervisorState::Running => match self.shared.snap.link.active_strategy() {
                    Some(id) => format!("zapret2 — обход включён ({})", self.shared.strategy_name(id)),
                    None => "zapret2 — обход включён".to_owned(),
                },
                SupervisorState::Starting => "zapret2 — запуск…".to_owned(),
                SupervisorState::Stopping => "zapret2 — остановка…".to_owned(),
                SupervisorState::Error => "zapret2 — ошибка движка".to_owned(),
                SupervisorState::Stopped => "zapret2 — обход выключен".to_owned(),
            };
            tray.set_tooltip(&text);
        }
    }

    fn quit_overlay(&self, ctx: &egui::Context) {
        theme::modal("quitting").show(ctx, |ui| {
            ui.set_width(320.0);
            ui.label(theme::title("Выход", 17.0));
            ui.add_space(4.0);
            theme::busy(ui, "Останавливаем обход и службу…");
        });
    }
}

impl eframe::App for NativeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.shared.rt.core.quitting() {
            if cfg!(windows) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                #[cfg(windows)]
                super::window::hide_main_window();
            } else {
                request_quit(&self.shared.rt);
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }

        if let Some(tour) = &mut self.tour {
            let page = tour.step(ctx);
            if tour.wants_dialog() && self.shared.classify.is_none() {
                self.shared.classify = Some(("youtube".to_owned(), "YouTube".to_owned()));
            }
            if tour.wants_tune_demo() && !self.shared.rt.core.tune_state().open {
                self.classifier.close(&self.shared.rt.core);
                self.shared.rt.core.show_demo_tune();
            }
            self.go(page);
        }
        self.shared.snap = self.shared.rt.core.snapshot();
        if self.shared.reload_settings || self.last_settings_reload.elapsed() > Duration::from_secs(5) {
            self.shared.reload_settings = false;
            self.last_settings_reload = Instant::now();
            self.shared.settings = settings::load_settings();
        }
        if self.shared.reload_strategies {
            self.shared.reload_strategies = false;
            match discover_strategies() {
                Ok(list) => self.shared.strategies = list,
                Err(error) => self.shared.err(error.to_string()),
            }
        }
        let accent = theme::parse_accent(self.shared.settings.accent_color.as_deref());
        if accent != self.accent {
            self.accent = accent;
            theme::apply(ctx, accent);
        }
        self.pages
            .set_watchers(self.page, &self.shared.rt.core);

        self.sidebar(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(Margin {
                        left: 26,
                        right: 26,
                        top: 20,
                        bottom: 0,
                    }),
            )
            .show(ctx, |ui| {
                self.top_bar(ui);
                egui::ScrollArea::vertical()
                    .id_salt(("page", self.page as u8))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.banners(ui);
                        self.pages.show(self.page, ui, &mut self.shared);
                        ui.add_space(24.0);
                    });
            });

        if let Some(page) = self.shared.nav.take() {
            self.go(page);
        }
        if let Some((target, name)) = self.shared.classify.take() {
            self.classifier.open(target, name);
        }
        self.tune.show(ctx, &mut self.shared);
        self.classifier.show(ctx, &mut self.shared);
        self.toasts(ctx);
        self.sync_tray();
        if self.shared.rt.core.quitting() {
            self.quit_overlay(ctx);
        }

        // Keep uptime counters and spinners alive without busy-looping.
        let interval = if self.shared.snap.link.running() { 1000 } else { 2000 };
        ctx.request_repaint_after(Duration::from_millis(interval));
    }
}

/// Explicit quit: stop everything, then end the process.
fn request_quit(rt: &Rt) {
    static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if QUIT.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    #[cfg(windows)]
    super::window::show_main_window();
    let core = rt.core.clone();
    rt.ctx.request_repaint();
    rt.handle.spawn(async move {
        core.shutdown().await;
        std::process::exit(0);
    });
}

pub fn quit(shared: &Shared) {
    request_quit(&shared.rt);
}

fn state_badge(state: SupervisorState) -> (&'static str, Color32) {
    match state {
        SupervisorState::Running => ("ВКЛ", GOOD),
        SupervisorState::Starting | SupervisorState::Stopping => ("…", WARN),
        SupervisorState::Error => ("ОШИБКА", theme::BAD),
        SupervisorState::Stopped => ("ВЫКЛ", TEXT_3),
    }
}

fn nav_item(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    accent: Color32,
    badge: impl FnOnce() -> Option<(&'static str, Color32)>,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    if active || response.hovered() {
        painter.rect_filled(
            rect,
            8,
            if active { theme::RAISED } else { theme::SURFACE },
        );
    }
    if active {
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + 9.0),
            Vec2::new(3.0, rect.height() - 18.0),
        );
        painter.rect_filled(bar, 2, accent);
    }
    let font = if active {
        egui::FontId::new(14.0, egui::FontFamily::Name(theme::SEMIBOLD.into()))
    } else {
        egui::FontId::proportional(14.0)
    };
    painter.text(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        if active { TEXT } else { TEXT_2 },
    );
    if let Some((text, color)) = badge() {
        let galley = painter.layout_no_wrap(
            text.to_owned(),
            egui::FontId::new(10.5, egui::FontFamily::Name(theme::SEMIBOLD.into())),
            color,
        );
        let size = galley.size() + Vec2::new(12.0, 4.0);
        let pill = egui::Rect::from_min_size(
            egui::pos2(rect.right() - size.x - 8.0, rect.center().y - size.y / 2.0),
            size,
        );
        painter.rect_filled(pill, 10, theme::wash(color, 0.18));
        painter.galley(pill.min + Vec2::new(6.0, 2.0), galley, color);
    }
    response
}

fn footer_row(ui: &mut egui::Ui, label: &str, value: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.label(theme::faint(label));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(6.0);
            ui.label(RichText::new(value).size(12.5).color(color));
        });
    });
}
