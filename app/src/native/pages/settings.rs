use eframe::egui::{self, RichText, Stroke, Vec2};

use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, BAD, GOOD, TEXT_2, TEXT_3, WARN};
use crate::platform::conflicts::ConflictItem;
use crate::platform::windivert_common::{WindivertDriverStatus, WindivertRepairResult};

#[derive(Default)]
pub struct SettingsPage {
    conflicts: Option<Vec<ConflictItem>>,
    conflicts_job: Job<Vec<ConflictItem>>,
    resolve_job: Job<Result<usize, String>>,
    driver: Option<WindivertDriverStatus>,
    driver_job: Job<WindivertDriverStatus>,
    repair_job: Job<WindivertRepairResult>,
    transport_error: Option<String>,
}

impl SettingsPage {
    pub fn on_enter(&mut self, shared: &mut Shared) {
        let _ = shared;
    }

    fn poll(&mut self, shared: &mut Shared) {
        if let Some(found) = self.conflicts_job.take() {
            self.conflicts = Some(found);
        }
        if let Some(result) = self.resolve_job.take() {
            match result {
                Ok(count) => {
                    shared.ok(format!("Устранено конфликтов: {count}"));
                    self.conflicts = Some(Vec::new());
                }
                Err(error) => shared.err(error),
            }
        }
        if let Some(status) = self.driver_job.take() {
            self.driver = Some(status);
        }
        if let Some(result) = self.repair_job.take() {
            if result.outcome == "failed" {
                shared.err(result.message);
            } else {
                shared.ok(result.message);
            }
            self.driver = None;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        self.poll(shared);
        self.protection(ui, shared);
        ui.add_space(12.0);
        self.maintenance(ui, shared);
        ui.add_space(12.0);
        self.appearance(ui, shared);
        ui.add_space(12.0);
        self.transports(ui, shared);
        ui.add_space(12.0);
        self.updates(ui, shared);
        ui.add_space(12.0);
        self.about(ui, shared);
    }

    fn protection(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::section(ui, "Работа обхода", None, |_| {}, |ui| {
            let s = shared.settings.clone();

            let mut watchdog = s.watchdog_enabled;
            theme::setting_row(
                ui,
                "Сторож стратегий",
                "Регулярно проверяет YouTube и Discord через текущую стратегию. Если две проверки подряд показали просадку, сам запускает автоподбор и переключается на лучшую.",
                |ui| {
                    if theme::toggle(ui, &mut watchdog).changed() {
                        shared.update_settings(|s| s.watchdog_enabled = watchdog);
                    }
                },
            );
            if s.watchdog_enabled {
                ui.horizontal(|ui| {
                    ui.label(theme::muted("Проверять каждые").size(13.0));
                    let current = s.watchdog_interval_minutes.clamp(5, 120);
                    let options = [(5u64, "5 мин"), (10, "10 мин"), (15, "15 мин"), (30, "30 мин"), (60, "1 час")];
                    let shown = options.iter().map(|(v, _)| *v).find(|v| *v == current).unwrap_or(current);
                    if let Some(next) = theme::segmented(ui, shown, &options) {
                        shared.update_settings(|s| s.watchdog_interval_minutes = next);
                    }
                });
                if let Some(at) = shared.snap.watchdog.last_check {
                    ui.label(theme::faint(format!("Последняя проверка сторожа: {}", theme::format_ago(at))));
                }
            }
            theme::divider(ui);

            let mut auto = s.auto_hostlist_enabled;
            theme::setting_row(
                ui,
                "Сама добавляет заблокированные сайты",
                "Программа замечает сайты, которые перестали открываться, и добавляет их в обход (файл list-auto.txt).",
                |ui| {
                    if theme::toggle(ui, &mut auto).changed()
                        && shared.update_settings(|s| s.auto_hostlist_enabled = auto)
                    {
                        shared.restart_for_setting();
                    }
                },
            );
            theme::divider(ui);

            let mut quic = s.quic_to_tcp;
            theme::setting_row(
                ui,
                "Режим QUIC → TCP",
                "Отключает QUIC (UDP/443), пока обход включён: браузеры сразу идут через TCP и не виснут на сломанном QUIC провайдера. Голос Discord и игры не трогает. Работает только на стратегиях zapret2 (winws2).",
                |ui| {
                    if theme::toggle(ui, &mut quic).changed()
                        && shared.update_settings(|s| s.quic_to_tcp = quic)
                    {
                        shared.restart_for_setting();
                    }
                },
            );
            theme::divider(ui);

            let mut monkey = s.monkey_driver;
            theme::setting_row(
                ui,
                "Скрытый драйвер",
                "Запускает драйвер обхода под другим именем, чтобы античиты игр не ругались на WinDivert. Нужен, только если игра не запускается или выкидывает с включённым обходом.",
                |ui| {
                    if theme::toggle(ui, &mut monkey).changed()
                        && shared.update_settings(|s| s.monkey_driver = monkey)
                    {
                        shared.restart_for_setting();
                    }
                },
            );
            theme::divider(ui);

            let mut debug = s.engine_debug;
            theme::setting_row(
                ui,
                "Подробный журнал движка",
                "Движок пишет в журнал каждый обработанный пакет. Только для диагностики: журнал растёт очень быстро. Выключите после проверки.",
                |ui| {
                    if theme::toggle(ui, &mut debug).changed()
                        && shared.update_settings(|s| s.engine_debug = debug)
                    {
                        shared.restart_for_setting();
                    }
                },
            );
        });
    }

    fn maintenance(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::section(ui, "Обслуживание", None, |_| {}, |ui| {
            theme::setting_row(
                ui,
                "Конфликтующие программы",
                "GoodbyeDPI, zapret от Flowseal и похожие утилиты занимают драйвер WinDivert.",
                |ui| {
                    let busy = self.conflicts_job.busy() || self.resolve_job.busy();
                    let found = self.conflicts.as_ref().is_some_and(|c| !c.is_empty());
                    if found {
                        if theme::primary_enabled(ui, !busy, "Устранить").clicked() {
                            let pid = shared.snap.link.status().and_then(|s| s.pid);
                            self.resolve_job.run_blocking(&shared.rt, move || {
                                crate::platform::conflicts::resolve_all_conflicts_excluding(pid)
                            });
                        }
                    } else if theme::button_enabled(ui, !busy, "Проверить").clicked() {
                        let pid = shared.snap.link.status().and_then(|s| s.pid);
                        self.conflicts_job.run_blocking(&shared.rt, move || {
                            crate::platform::conflicts::scan_conflicts_excluding(pid)
                        });
                    }
                },
            );
            match &self.conflicts {
                Some(list) if list.is_empty() => {
                    ui.label(RichText::new("Конфликтов не найдено").color(GOOD).size(13.0));
                }
                Some(list) => {
                    for item in list {
                        ui.label(RichText::new(format!("• {} — {}", item.name, item.description)).color(WARN).size(13.0));
                    }
                }
                None => {}
            }
            theme::divider(ui);

            theme::setting_row(
                ui,
                "Драйвер WinDivert",
                "Экстренный сброс: останавливает службу драйвера, выгружает его и чистит регистрацию. Помогает, когда обход не стартует с ошибкой драйвера.",
                |ui| {
                    let stopped = !matches!(
                        shared.snap.link.state(),
                        crate::engine::SupervisorState::Running
                            | crate::engine::SupervisorState::Starting
                            | crate::engine::SupervisorState::Stopping
                    );
                    if theme::danger(ui, stopped && !self.repair_job.busy() && shared.elevated, "Сбросить")
                        .on_hover_text(if stopped { "После сброса может понадобиться перезагрузка" } else { "Сначала выключите обход" })
                        .clicked()
                    {
                        self.repair_job.run_blocking(&shared.rt, crate::platform::windivert::repair_windivert_driver);
                    }
                    if theme::button_enabled(ui, !self.driver_job.busy(), "Проверить").clicked() {
                        self.driver_job.run_blocking(&shared.rt, crate::platform::windivert::check_windivert_driver);
                    }
                },
            );
            if self.driver_job.busy() || self.repair_job.busy() {
                theme::busy(ui, "Работаем с драйвером…");
            } else if let Some(status) = &self.driver {
                let color = match status.state.as_str() {
                    "ok" | "not_installed" => GOOD,
                    "check_failed" => TEXT_2,
                    _ => WARN,
                };
                // A running bypass holds the driver open: say so instead of
                // "not loaded", which reads as a fault while it works.
                let running = shared.snap.link.state() == crate::engine::SupervisorState::Running;
                if running && status.state == "not_installed" {
                    ui.label(RichText::new("Обход запущен, драйвер работает.").color(GOOD).size(13.0));
                } else {
                    ui.label(RichText::new(&status.message).color(color).size(13.0));
                }
            }
        });
    }

    fn appearance(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::section(ui, "Цвет акцента", Some("Тема остаётся тёмной, меняется только цвет акцентов."), |_| {}, |ui| {
            let current = theme::parse_accent(shared.settings.accent_color.as_deref());
            ui.horizontal_wrapped(|ui| {
                for (value, label, color) in theme::ACCENTS {
                    let active = *color == current;
                    let (rect, response) = ui.allocate_exact_size(Vec2::new(30.0, 30.0), egui::Sense::click());
                    let response = response
                        .on_hover_text(*label)
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().circle_filled(rect.center(), 11.0, *color);
                    if active {
                        ui.painter().circle_stroke(rect.center(), 14.0, Stroke::new(2.0_f32, theme::TEXT));
                    } else if response.hovered() {
                        ui.painter().circle_stroke(rect.center(), 14.0, Stroke::new(1.0_f32, TEXT_3));
                    }
                    if response.clicked() && !active {
                        let value = (*value).to_owned();
                        shared.update_settings(|s| s.accent_color = Some(value));
                    }
                }
            });
        });
    }

    fn transports(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        egui::CollapsingHeader::new(theme::strong("Транспорты (эксперимент)").size(15.0))
            .id_salt("transports")
            .show(ui, |ui| {
                theme::paragraph(
                    ui,
                    "Маскировочные транспорты — исследовательский каркас поверх стратегий. Сегодня ни один экспериментальный транспорт не готов: для реальной маскировки нужна серверная инфраструктура. Недоступный транспорт честно откажет с причиной.",
                );
                if let Some(error) = &self.transport_error {
                    ui.label(RichText::new(error).color(BAD).size(13.0));
                }
                let active = shared
                    .settings
                    .active_transport_id
                    .clone()
                    .unwrap_or_else(|| "direct".to_owned());
                for view in crate::engine::transport::global_registry().list() {
                    theme::tile(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 140.0).max(200.0));
                                ui.horizontal(|ui| {
                                    ui.label(theme::strong(&view.name).size(14.0));
                                    if view.experimental {
                                        theme::pill(ui, "Эксперимент", WARN);
                                    }
                                });
                                ui.label(theme::faint(&view.description));
                                if let Some(reason) = &view.unavailable_reason {
                                    ui.label(RichText::new(format!("Недоступен: {reason}")).color(TEXT_3).size(12.5));
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if view.id == active {
                                    theme::pill(ui, "АКТИВЕН", GOOD);
                                } else if theme::button_enabled(ui, view.available, "Выбрать").clicked() {
                                    match select_transport(&view.id) {
                                        Ok(()) => {
                                            self.transport_error = None;
                                            shared.reload_settings();
                                            shared.ok(format!("Транспорт «{}» применится при следующем запуске обхода", view.name));
                                        }
                                        Err(error) => self.transport_error = Some(error),
                                    }
                                }
                            });
                        });
                    });
                    ui.add_space(2.0);
                }
            });
    }

    fn updates(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        use crate::native::backend::UpdateStage;
        let core = shared.rt.core.clone();
        let view = core.update_view();
        theme::section(
            ui,
            "Обновления",
            Some("Новые версии берутся из релизов GitHub. Архив проверяется по SHA256, папка программы заменяется целиком, ваши списки и настройки сохраняются."),
            |_| {},
            |ui| {
                let mut auto = shared.settings.auto_update_enabled;
                theme::setting_row(ui, "Проверять автоматически", "При запуске и раз в 6 часов. Устанавливается только по вашей кнопке.", |ui| {
                    if theme::toggle(ui, &mut auto).changed() {
                        shared.update_settings(|s| s.auto_update_enabled = auto);
                    }
                });
                theme::divider(ui);
                ui.horizontal(|ui| {
                    ui.label(theme::muted(format!("Установлена версия {}", env!("CARGO_PKG_VERSION"))));
                    let busy = view.stage != UpdateStage::Idle;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button_enabled(ui, !busy, "Проверить").clicked() {
                            let core = core.clone();
                            shared.rt.spawn(async move { core.check_updates(true).await });
                        }
                    });
                });
                match view.stage {
                    UpdateStage::Checking => theme::busy(ui, "Проверяем GitHub…"),
                    UpdateStage::Downloading(percent) => {
                        ui.label(theme::muted(format!("Загрузка обновления… {percent}%")));
                        ui.add(egui::ProgressBar::new(percent as f32 / 100.0).desired_height(6.0).fill(theme::accent(ui)));
                    }
                    UpdateStage::Installing => theme::busy(ui, "Устанавливаем: обход остановится, программа перезапустится сама…"),
                    UpdateStage::Idle => {}
                }
                if let Some(error) = &view.error {
                    ui.label(RichText::new(error).color(BAD).size(13.0));
                }
                if let Some(info) = &view.info {
                    if info.update_available {
                        ui.add_space(4.0);
                        theme::banner(ui, theme::accent(ui), |ui| {
                            ui.label(theme::strong(format!("Доступна версия {}", info.latest_version)));
                            if !info.release_notes.trim().is_empty() {
                                egui::CollapsingHeader::new(RichText::new("Что нового").size(13.0))
                                    .id_salt("release-notes")
                                    .show(ui, |ui| {
                                        egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                                            ui.add(egui::Label::new(theme::muted(info.release_notes.trim()).size(13.0)).wrap());
                                        });
                                    });
                            }
                            if shared.snap.link.running() {
                                ui.label(RichText::new("На время установки обход выключится, соединения прервутся.").color(WARN).size(13.0));
                            }
                            ui.horizontal(|ui| {
                                let idle = view.stage == UpdateStage::Idle;
                                if theme::primary_enabled(ui, idle && shared.elevated, "Обновить").clicked() {
                                    let core = core.clone();
                                    shared.rt.spawn(async move { core.install_update().await });
                                }
                                if theme::link(ui, "Открыть на GitHub").clicked() {
                                    super::telegram::open_url(&info.release_url, shared);
                                }
                            });
                        });
                    } else if view.stage == UpdateStage::Idle && view.error.is_none() {
                        ui.label(RichText::new("У вас последняя версия").color(GOOD).size(13.0));
                    }
                }
            },
        );
    }

    fn about(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::section(ui, "О программе", None, |_| {}, |ui| {
            ui.label(theme::muted(format!(
                "zapret2 GUI {} — нативный интерфейс на egui",
                env!("CARGO_PKG_VERSION")
            )));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for (label, url) in [
                    ("Репозиторий программы", "https://github.com/a0gzy/zapret2-gpui"),
                    ("zapret2-gui (основа)", "https://github.com/mqclass/zapret2-gui"),
                    ("zapret2 (bol-van)", "https://github.com/bol-van/zapret2"),
                    ("Пресеты Flowseal", "https://github.com/Flowseal/zapret-discord-youtube"),
                ] {
                    if theme::link(ui, label).on_hover_text(url).clicked() {
                        super::telegram::open_url(url, shared);
                    }
                }
            });
            ui.add_space(4.0);
            theme::banner(ui, WARN, |ui| {
                ui.label(theme::strong("Качайте программу только с GitHub"));
                theme::paragraph(ui, "У программы нет других официальных страниц, групп и каналов. Сборки с других сайтов могут содержать вирусы.");
            });
            ui.add_space(8.0);
            if theme::danger(ui, true, "Выйти из программы")
                .on_hover_text("Остановить обход, службу и закрыть приложение. Крестик окна только сворачивает в трей.")
                .clicked()
            {
                crate::native::app::quit(shared);
            }
        });
    }
}

/// Mirrors the backend rule: unknown and unavailable transports are
/// refused with a reason, never stored silently.
fn select_transport(id: &str) -> Result<(), String> {
    use crate::engine::transport::{global_registry, TransportAvailability, TransportConfig};
    let registry = global_registry();
    let transport = registry
        .get(id)
        .ok_or_else(|| format!("Неизвестный транспорт «{id}»"))?;
    if let TransportAvailability::Unavailable { reason } = transport.is_available() {
        return Err(format!("Транспорт «{}» недоступен: {reason}", transport.name()));
    }
    crate::platform::settings::update_settings(|s| {
        s.active_transport_id = (id != "direct").then(|| id.to_owned());
        s.transport_configs
            .entry(id.to_owned())
            .or_insert_with(|| TransportConfig::for_transport(id));
    })
}
