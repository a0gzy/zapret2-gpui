use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Sense, Stroke, Vec2};

use super::Page;
use crate::engine::probes::ProbeMetric;
use crate::engine::SupervisorState;
use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, BAD, GOOD, TEXT, TEXT_2, TEXT_3, WARN};
use crate::platform::conflicts::ConflictItem;
use crate::platform::settings::{AppSplitMode, SplitTunnelMode};

#[derive(Default)]
pub struct HomePage {
    conflicts: Vec<ConflictItem>,
    scan: Job<Vec<ConflictItem>>,
    resolve: Job<Result<usize, String>>,
    repair: Job<Result<crate::platform::windivert_common::WindivertRepairResult, String>>,
    last_scan: Option<Instant>,
    missing_engine: Option<String>,
}

impl HomePage {
    pub fn on_enter(&mut self, shared: &mut Shared) {
        self.rescan(shared);
    }

    fn rescan(&mut self, shared: &Shared) {
        if self.scan.busy() {
            return;
        }
        self.last_scan = Some(Instant::now());
        self.missing_engine = crate::native::backend::engine_files_problem();
        let pid = shared.snap.link.status().and_then(|s| s.pid);
        self.scan.run_blocking(&shared.rt, move || {
            crate::platform::conflicts::scan_conflicts_excluding(pid)
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        if self
            .last_scan
            .is_none_or(|at| at.elapsed() > Duration::from_secs(30))
        {
            self.rescan(shared);
        }
        if let Some(found) = self.scan.take() {
            self.conflicts = found;
        }
        if let Some(result) = self.resolve.take() {
            match result {
                Ok(count) => {
                    shared.ok(format!("Устранено конфликтующих программ и служб: {count}"));
                    self.rescan(shared);
                }
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.repair.take() {
            match result {
                Ok(report) => shared.info(report.message),
                Err(error) => shared.err(error),
            }
        }

        if let Some(problem) = &self.missing_engine {
            theme::banner(ui, BAD, |ui| {
                ui.label(theme::strong("Движок не установлен"));
                theme::paragraph(ui, problem);
            });
            ui.add_space(12.0);
        }
        self.conflict_banner(ui, shared);
        self.engine_error_banner(ui, shared);
        self.hero(ui, shared);
        ui.add_space(12.0);

        ui.columns(2, |cols| {
            strategy_card(&mut cols[0], shared);
            mode_card(&mut cols[1], shared);
        });
        ui.add_space(12.0);
        services_card(ui, shared);
        ui.add_space(12.0);
        status_footer(ui, shared);
    }

    fn conflict_banner(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        if self.conflicts.is_empty() {
            return;
        }
        theme::banner(ui, WARN, |ui| {
            ui.label(theme::strong("Мешают другие программы обхода"));
            theme::paragraph(
                ui,
                "Запущен сторонний zapret, GoodbyeDPI или похожая утилита. Они занимают драйвер WinDivert и не дают zapret2 работать.",
            );
            for item in &self.conflicts {
                let kind = if item.kind == "service" { "служба" } else { "процесс" };
                ui.label(theme::faint(format!("• {} ({kind}) — {}", item.name, item.description)));
            }
            ui.add_space(4.0);
            if theme::primary_enabled(ui, !self.resolve.busy(), "Остановить их и освободить драйвер")
                .clicked()
            {
                let pid = shared.snap.link.status().and_then(|s| s.pid);
                self.resolve.run_blocking(&shared.rt, move || {
                    crate::platform::conflicts::resolve_all_conflicts_excluding(pid)
                });
            }
        });
        ui.add_space(12.0);
    }

    fn engine_error_banner(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let Some(status) = shared.snap.link.status() else {
            return;
        };
        if status.state == SupervisorState::Running {
            return;
        }
        let Some(code) = status.last_engine_error.as_deref() else {
            return;
        };
        let (title, body) = match code {
            "windivert_conflict" => (
                "Драйвер обхода занят другим приложением",
                "Сетевой драйвер WinDivert занят другим обходом или завис после него. Закройте GoodbyeDPI, другой zapret или похожий инструмент, перезагрузите компьютер и включите обход ещё раз.",
            ),
            "windivert_in_use" => (
                "Античит игры блокирует драйвер обхода",
                "Система отказала драйверу WinDivert в регистрации — обычно так делает античит запущенной игры. Закройте игру и включите обход ещё раз, или сначала включите обход, а потом запускайте игру.",
            ),
            "windivert_driver_broken" => (
                "Драйвер обхода сломан",
                "Служба драйвера WinDivert отключена или указывает на папку, которой больше нет. Так бывает, когда новая версия распакована в новую папку, а старая удалена.",
            ),
            _ => return,
        };
        let state = status.state;
        theme::banner(ui, BAD, |ui| {
            ui.label(theme::strong(title));
            theme::paragraph(ui, body);
            if code == "windivert_driver_broken" {
                ui.add_space(4.0);
                let can = matches!(state, SupervisorState::Stopped | SupervisorState::Error);
                if theme::primary_enabled(ui, can && !self.repair.busy(), "Починить драйвер").clicked() {
                    self.repair.run_blocking(&shared.rt, || {
                        Ok(crate::platform::windivert::repair_windivert_driver())
                    });
                }
            }
        });
        ui.add_space(12.0);
    }

    fn hero(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let link = shared.snap.link.clone();
        let state = link.state();
        let accent = theme::accent(ui);
        let (headline, color, text) = match state {
            SupervisorState::Running => (
                "Обход работает",
                GOOD,
                "YouTube, Discord и другие заблокированные сайты открываются через обход. Остальные сайты работают как обычно.",
            ),
            SupervisorState::Starting => ("Подключаемся…", WARN, "Запускаем движок, подождите немного."),
            SupervisorState::Stopping => ("Отключаемся…", WARN, "Останавливаем движок, подождите немного."),
            SupervisorState::Error => (
                "Ошибка движка",
                BAD,
                "Движок остановился с ошибкой. Подробности — в журнале. Попробуйте другую стратегию или автоподбор.",
            ),
            SupervisorState::Stopped => (
                "Обход выключен",
                TEXT,
                "Заблокированные сайты сейчас могут не открываться. Нажмите круглую кнопку, чтобы включить обход.",
            ),
        };
        let transition = matches!(state, SupervisorState::Starting | SupervisorState::Stopping);
        let running = matches!(state, SupervisorState::Running | SupervisorState::Starting);

        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 160.0).max(200.0));
                    ui.add_space(4.0);
                    ui.label(theme::caps("Состояние"));
                    ui.add_space(2.0);
                    ui.label(theme::title(headline, 30.0).color(color));
                    ui.add_space(2.0);
                    theme::paragraph(ui, text);
                    ui.add_space(8.0);
                    if let Some(status) = link.status() {
                        if state == SupervisorState::Running {
                            ui.horizontal_wrapped(|ui| {
                                let name = if status.active_custom_args {
                                    "свои параметры".to_owned()
                                } else {
                                    status
                                        .active_strategy
                                        .as_deref()
                                        .map(|id| shared.strategy_name(id))
                                        .unwrap_or_else(|| "—".to_owned())
                                };
                                meta(ui, "Стратегия", &name);
                                meta(ui, "Работает", &theme::format_uptime(status.uptime_secs));
                                if let Some(pid) = status.pid {
                                    meta(ui, "PID", &pid.to_string());
                                }
                            });
                        }
                    }
                    if matches!(link, crate::native::backend::Link::Connecting) {
                        theme::busy(ui, "Подключаемся к службе…");
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    let label = if running { "Выключить" } else { "Включить" };
                    let ring = match state {
                        SupervisorState::Running => GOOD,
                        SupervisorState::Starting | SupervisorState::Stopping => WARN,
                        SupervisorState::Error => BAD,
                        SupervisorState::Stopped => accent,
                    };
                    let enabled = !transition && !shared.rt.core.probe_cycle_running();
                    if power_button(ui, ring, running, enabled, label).clicked() {
                        if running {
                            shared.stop();
                        } else if !shared.elevated && cfg!(windows) {
                            if let Err(error) = crate::platform::relaunch_elevated() {
                                shared.err(error.to_string());
                            }
                        } else {
                            shared.start(None);
                        }
                    }
                });
            });
        });
    }
}

fn meta(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(theme::faint(label));
    ui.label(egui::RichText::new(value).color(TEXT_2).size(13.0));
    ui.add_space(10.0);
}

/// Large round on/off button with a power glyph.
fn power_button(
    ui: &mut egui::Ui,
    ring: Color32,
    on: bool,
    enabled: bool,
    label: &str,
) -> egui::Response {
    let size = Vec2::new(120.0, 140.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let response = if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    let label_text = label.to_owned();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &label_text));
    let painter = ui.painter();
    let center = egui::pos2(rect.center().x, rect.top() + 56.0);
    let hover = ui.ctx().animate_bool_responsive(response.id, response.hovered() && enabled);
    let radius = 50.0 + hover * 2.0;
    let fill = if on {
        theme::wash(ring, 0.22)
    } else {
        theme::RAISED
    };
    painter.circle_filled(center, radius + 8.0, theme::wash(ring, 0.06 + hover * 0.06));
    painter.circle(center, radius, fill, Stroke::new(2.5_f32, ring));
    let glyph = if enabled { if on { ring } else { TEXT } } else { TEXT_3 };
    let stroke = Stroke::new(3.0_f32, glyph);
    let points: Vec<egui::Pos2> = (0..=36)
        .map(|i| {
            let t = -std::f32::consts::FRAC_PI_2 + 0.62 + i as f32 * (std::f32::consts::TAU - 1.24) / 36.0;
            center + Vec2::new(t.cos(), t.sin()) * 18.0
        })
        .collect();
    painter.add(egui::Shape::line(points, stroke));
    painter.line_segment([center - Vec2::new(0.0, 24.0), center - Vec2::new(0.0, 6.0)], stroke);
    painter.text(
        egui::pos2(center.x, rect.bottom() - 10.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::new(13.5, egui::FontFamily::Name(theme::SEMIBOLD.into())),
        if enabled { TEXT } else { TEXT_3 },
    );
    response
}

fn strategy_card(ui: &mut egui::Ui, shared: &mut Shared) {
    theme::card(ui, |ui| {
        ui.set_min_height(150.0);
        ui.label(theme::caps("Стратегия"));
        ui.add_space(2.0);
        let link = &shared.snap.link;
        let (id, note) = match link.active_strategy() {
            Some(id) if link.running() => (Some(id.to_owned()), "работает сейчас"),
            _ => (
                shared.settings.last_strategy_id.clone(),
                "будет запущена при включении",
            ),
        };
        let strategy = id
            .as_deref()
            .and_then(|id| shared.strategies.iter().find(|s| s.id == id))
            .cloned();
        match &strategy {
            Some(s) => {
                ui.label(theme::title(&s.name, 17.0));
                ui.label(theme::faint(note));
                ui.add_space(2.0);
                ui.add(egui::Label::new(theme::muted(&s.description).size(13.0)).wrap().truncate());
            }
            None => {
                ui.label(theme::title("Не выбрана", 17.0));
                theme::paragraph(ui, "Будет использована стратегия по умолчанию. Лучше подобрать её автоматически.");
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let busy = shared.rt.core.probe_cycle_running();
            if theme::primary_enabled(ui, !busy, "Подобрать автоматически")
                .on_hover_text("Движок по очереди проверит стратегии и найдёт лучшую для вашего провайдера")
                .clicked()
            {
                shared.start_autotune();
            }
            if theme::button(ui, "Сменить").clicked() {
                shared.nav = Some(Page::Strategies);
            }
        });
    });
}

fn mode_card(ui: &mut egui::Ui, shared: &mut Shared) {
    theme::card(ui, |ui| {
        ui.set_min_height(150.0);
        ui.label(theme::caps("Режим туннелирования"));
        ui.add_space(4.0);
        let current = shared.settings.split_tunnel_mode;
        if let Some(mode) = theme::segmented(
            ui,
            current,
            &[
                (SplitTunnelMode::Full, "Полный"),
                (SplitTunnelMode::Strict, "Строгий"),
                (SplitTunnelMode::GameMode, "Игровой"),
            ],
        ) {
            if shared.update_settings(|s| s.split_tunnel_mode = mode) && shared.snap.link.running() {
                shared.info("Режим изменён. Перезапустите обход, чтобы он вступил в силу.");
            }
        }
        ui.add_space(4.0);
        let text = match current {
            SplitTunnelMode::Full => "Обход для всех сайтов из списков, как задумано в стратегии.",
            SplitTunnelMode::Strict => "Обход только для YouTube и Discord. Остальные сайты идут без изменений.",
            SplitTunnelMode::GameMode => "Обычный обход плюс игровые порты и голос Discord.",
        };
        theme::paragraph(ui, text);
        ui.label(theme::faint("Действует на стратегии Flowseal и Lua-пресеты."));

        let applied = shared
            .snap
            .link
            .status()
            .filter(|s| s.state == SupervisorState::Running)
            .and_then(|s| s.split_tunnel_applied_mode.clone());
        let wanted = match current {
            SplitTunnelMode::Full => "full",
            SplitTunnelMode::Strict => "strict",
            SplitTunnelMode::GameMode => "game_mode",
        };
        if applied.is_some_and(|mode| mode != wanted) {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Нужен перезапуск обхода").color(WARN).size(13.0));
                if theme::link(ui, "Перезапустить").clicked() {
                    shared.restart_for_setting();
                }
            });
        }
    });
}

fn services_card(ui: &mut egui::Ui, shared: &mut Shared) {
    let probing = shared.snap.probing;
    let busy = shared.rt.core.probe_cycle_running();
    theme::section(
        ui,
        "Доступность сервисов",
        Some("Проверка идёт через текущее состояние обхода"),
        |ui| {
            if theme::button_enabled(ui, !probing && !busy, "Проверить").clicked() {
                let core = shared.rt.core.clone();
                shared.rt.spawn(async move {
                    core.refresh_probes(true).await;
                });
            }
            if probing {
                ui.add(egui::Spinner::new().size(14.0));
            }
        },
        |ui| {
            let report = shared.snap.report.clone();
            ui.columns(4, |cols| {
                service_tile(&mut cols[0], "YouTube", &report.youtube);
                service_tile(&mut cols[1], "Discord", &report.discord);
                service_tile(&mut cols[2], "Голос Discord", &report.discord_voice);
                service_tile(&mut cols[3], "Telegram", &report.telegram);
            });
        },
    );
}

fn service_tile(ui: &mut egui::Ui, name: &str, metric: &ProbeMetric) {
    theme::tile(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::strong(name).size(13.5));
        ui.horizontal(|ui| {
            theme::dot(ui, theme::status_color(metric.status));
            ui.label(
                egui::RichText::new(theme::status_text(metric.status))
                    .color(theme::status_color(metric.status))
                    .size(13.0),
            );
        });
        let ms = metric
            .latency_ms
            .map_or_else(|| "—".to_owned(), |ms| format!("{ms} мс"));
        ui.label(theme::faint(ms));
    })
    .response
    .on_hover_text(&metric.message);
}

fn status_footer(ui: &mut egui::Ui, shared: &mut Shared) {
    let s = &shared.settings;
    ui.horizontal_wrapped(|ui| {
        let watchdog = if shared.snap.watchdog.escalating {
            ("Сторож подбирает новую стратегию…".to_owned(), WARN)
        } else if s.watchdog_enabled {
            (
                format!(
                    "Сторож включён, проверка каждые {} мин",
                    s.watchdog_interval_minutes.clamp(5, 120)
                ),
                GOOD,
            )
        } else {
            ("Сторож выключен".to_owned(), TEXT_3)
        };
        theme::dot(ui, watchdog.1);
        ui.label(theme::muted(watchdog.0).size(13.0));
        ui.add_space(14.0);

        let split = match s.app_split_mode {
            AppSplitMode::Disabled => "Разделение по приложениям выключено".to_owned(),
            AppSplitMode::Allowlist => format!("Обход только для приложений: {}", s.app_split_list.len()),
            AppSplitMode::Blocklist => format!("Приложений вне обхода: {}", s.app_split_list.len()),
        };
        theme::dot(ui, if s.app_split_mode == AppSplitMode::Disabled { TEXT_3 } else { GOOD });
        ui.label(theme::muted(split).size(13.0));

        if let Some(Ok(tg)) = &shared.snap.tg {
            if tg.state == SupervisorState::Running {
                ui.add_space(14.0);
                theme::dot(ui, GOOD);
                ui.label(theme::muted(format!("Telegram-мост на порту {}", tg.port)).size(13.0));
            }
        }
    });
    if let Some(event) = &shared.snap.watchdog.last_event {
        ui.label(theme::faint(event));
    }
}
