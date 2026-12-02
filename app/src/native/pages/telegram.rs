use eframe::egui::{self, RichText};

use crate::engine::{SupervisorState, TgProxyStatus};
use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, BAD, GOOD, TEXT_3, WARN};

#[derive(Default)]
pub struct TelegramPage {
    toggle: Job<Result<(), String>>,
    save: Job<Result<(), String>>,
    regen: Job<Result<String, String>>,
    test: Job<Result<u64, String>>,
    test_result: Option<Result<u64, String>>,
    port: String,
    secret: String,
    loaded: bool,
}

impl TelegramPage {
    fn poll(&mut self, shared: &mut Shared) {
        if let Some(Err(error)) = self.toggle.take() {
            shared.err(error);
        }
        if let Some(result) = self.save.take() {
            match result {
                Ok(()) => shared.ok("Настройки моста сохранены"),
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.regen.take() {
            match result {
                Ok(secret) => {
                    self.secret = secret;
                    shared.ok("Новый secret создан. Обновите прокси в Telegram.");
                }
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.test.take() {
            self.test_result = Some(result);
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        self.poll(shared);
        let status = match &shared.snap.tg {
            Some(Ok(status)) => Some(status.clone()),
            Some(Err(error)) => {
                theme::banner(ui, BAD, |ui| {
                    ui.label(theme::strong("Не удалось получить состояние моста"));
                    ui.label(theme::muted(error));
                });
                ui.add_space(10.0);
                None
            }
            None => None,
        };
        if let Some(status) = &status {
            if !self.loaded {
                self.loaded = true;
                self.port = status.port.to_string();
                self.secret = status.secret.clone();
            }
        }

        self.status_card(ui, shared, status.as_ref());
        ui.add_space(12.0);
        if let Some(status) = &status {
            self.connection_card(ui, shared, status);
            ui.add_space(12.0);
            self.settings_card(ui, shared, status);
        } else {
            self.offline_card(ui, shared);
        }
    }

    fn status_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared, status: Option<&TgProxyStatus>) {
        let state = status.map_or(SupervisorState::Stopped, |s| s.state);
        let on = matches!(state, SupervisorState::Running | SupervisorState::Starting);
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 160.0).max(260.0));
                    ui.label(theme::caps("Локальный MTProto-мост"));
                    let (text, color) = match state {
                        SupervisorState::Running => ("Мост работает", GOOD),
                        SupervisorState::Starting => ("Запускаем…", WARN),
                        SupervisorState::Stopping => ("Останавливаем…", WARN),
                        SupervisorState::Error => ("Ошибка моста", BAD),
                        SupervisorState::Stopped => ("Мост выключен", theme::TEXT),
                    };
                    ui.label(theme::title(text, 24.0).color(color));
                    theme::paragraph(
                        ui,
                        "Telegram подключается к прокси на этом компьютере, а мост сам доводит трафик до серверов Telegram. Работает вместе с основным обходом, ничего скачивать не нужно.",
                    );
                    if let Some(status) = status {
                        if state == SupervisorState::Running {
                            ui.label(theme::faint(format!(
                                "Работает {} · порт {}",
                                theme::format_uptime(status.uptime_secs),
                                status.port
                            )));
                        }
                        if let Some(error) = &status.last_error {
                            ui.label(RichText::new(error).color(BAD).size(13.0));
                        }
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = self.toggle.busy()
                        || matches!(state, SupervisorState::Starting | SupervisorState::Stopping);
                    let mut value = on;
                    if theme::toggle_enabled(ui, !busy, &mut value).changed() {
                        let core = shared.rt.core.clone();
                        if value {
                            self.toggle.run(&shared.rt, async move { core.tg_start().await });
                        } else {
                            self.toggle.run(&shared.rt, async move { core.tg_stop().await });
                        }
                    }
                    if busy {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                });
            });

            if let Some(status) = status {
                if status.telegram_unreachable {
                    ui.add_space(8.0);
                    theme::banner(ui, WARN, |ui| {
                        ui.label(theme::strong("Telegram сейчас недостижим"));
                        theme::paragraph(ui, "Мост запущен, но транспорты Telegram не отвечают. Это ограничение сети провайдера, а не настроек моста. Мост продолжит попытки и восстановится сам.");
                    });
                }
                if status.stale_secret_detected || status.secret_rotated {
                    ui.add_space(8.0);
                    theme::banner(ui, WARN, |ui| {
                        if status.secret_rotated {
                            ui.label(theme::strong("Secret моста изменился"));
                            theme::paragraph(ui, "Сохранённый secret потерян, мост создал новый. Удалите старый прокси в Telegram и добавьте актуальный по ссылке ниже.");
                        } else {
                            ui.label(theme::strong("Клиент со старой ссылкой"));
                            theme::paragraph(ui, "Telegram пытается подключиться со старым secret. Удалите старый прокси в настройках Telegram и добавьте актуальный.");
                        }
                    });
                }
            }
        });
    }

    fn connection_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared, status: &TgProxyStatus) {
        theme::card(ui, |ui| {
            theme::header(
                ui,
                "Подключение Telegram",
                Some("Настройки → Продвинутые настройки → Тип подключения → Прокси → MTProto. Или просто откройте ссылку."),
                |ui| {
                    let can_test = status.state == SupervisorState::Running && !self.test.busy();
                    if theme::button_enabled(ui, can_test, "Проверить соединение")
                        .on_hover_text("Настоящий handshake через мост до серверов Telegram")
                        .clicked()
                    {
                        let core = shared.rt.core.clone();
                        self.test.run(&shared.rt, async move { core.tg_test().await });
                    }
                },
            );
            {
                if self.test.busy() {
                    theme::busy(ui, "Проверяем…");
                } else if let Some(result) = &self.test_result {
                    match result {
                        Ok(ms) => ui.label(RichText::new(format!("Мост работает, Telegram ответил за {ms} мс")).color(GOOD)),
                        Err(error) => ui.label(RichText::new(error).color(BAD)),
                    };
                }
                let host = status.lan_ip.clone().filter(|_| status.lan_enabled).unwrap_or_else(|| status.host.clone());
                let shown_secret = if status.link_secret.is_empty() { &status.secret } else { &status.link_secret };
                egui::Grid::new("tg-conn").num_columns(3).spacing([16.0, 8.0]).show(ui, |ui| {
                    ui.label(theme::faint("Сервер"));
                    ui.label(RichText::new(&host).monospace());
                    if theme::link(ui, "Копировать").clicked() {
                        ui.ctx().copy_text(host.clone());
                        shared.ok("Скопировано");
                    }
                    ui.end_row();
                    ui.label(theme::faint("Порт"));
                    ui.label(RichText::new(status.port.to_string()).monospace());
                    if theme::link(ui, "Копировать").clicked() {
                        ui.ctx().copy_text(status.port.to_string());
                        shared.ok("Скопировано");
                    }
                    ui.end_row();
                    ui.label(theme::faint("Secret"));
                    if shown_secret.is_empty() {
                        ui.label(theme::muted("ещё не создан — включите мост"));
                        ui.label("");
                    } else {
                        ui.label(RichText::new(shown_secret).monospace());
                        if theme::link(ui, "Копировать").clicked() {
                            ui.ctx().copy_text(shown_secret.clone());
                            shared.ok("Скопировано");
                        }
                    }
                    ui.end_row();
                });
                if !status.tg_link.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if theme::primary(ui, "Открыть в Telegram").clicked() {
                            open_url(&status.tg_link, shared);
                        }
                        if theme::button(ui, "Скопировать ссылку").clicked() {
                            ui.ctx().copy_text(status.tg_link.clone());
                            shared.ok("Ссылка скопирована");
                        }
                    });
                }
            }
        });
    }

    fn settings_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared, status: &TgProxyStatus) {
        let stopped = matches!(status.state, SupervisorState::Stopped | SupervisorState::Error);
        theme::section(ui, "Настройки моста", None, |_| {}, |ui| {
            if !stopped {
                ui.label(RichText::new("Чтобы менять настройки, сначала выключите мост.").color(WARN).size(13.0));
                ui.add_space(4.0);
            }
            ui.add_enabled_ui(stopped, |ui| {
                ui.label(theme::muted("Режим подключения").size(13.0));
                let mode = crate::engine::tgproxy::normalize_mode(&status.mode);
                if let Some(next) = theme::segmented(
                    ui,
                    mode,
                    &[("auto", "Авто"), ("cfproxy", "Через Cloudflare"), ("direct", "Напрямую")],
                ) {
                    let core = shared.rt.core.clone();
                    let mode = next.to_owned();
                    self.save.run(&shared.rt, async move { core.tg_set_mode(mode).await });
                }
                ui.label(theme::faint(match mode {
                    "cfproxy" => "Сначала путь через Cloudflare, потом остальные. Помогает, когда прямые соединения режутся.",
                    "direct" => "Только прямые соединения с Telegram, без Cloudflare.",
                    _ => "Сам выбирает рабочий путь: через Cloudflare, напрямую или запасной.",
                }));
                ui.add_space(8.0);

                let mut lan = status.lan_enabled;
                ui.horizontal(|ui| {
                    if theme::toggle(ui, &mut lan).changed() {
                        let core = shared.rt.core.clone();
                        self.save.run(&shared.rt, async move { core.tg_set_lan(lan).await });
                    }
                    ui.label(theme::muted("Доступ из локальной сети (для телефона)").size(13.5));
                });
                ui.label(theme::faint("Мост будет слушать не только этот компьютер, но и локальную сеть. Телефон должен быть в той же Wi-Fi сети."));
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label(theme::muted("Порт").size(13.0));
                    theme::input(ui, &mut self.port, "1443", 80.0);
                    ui.add_space(10.0);
                    ui.label(theme::muted("Secret").size(13.0));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.secret)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(300.0)
                            .margin(egui::Margin::symmetric(10, 7)),
                    );
                    if theme::button_enabled(ui, !self.regen.busy(), "Сгенерировать").clicked() {
                        let core = shared.rt.core.clone();
                        self.regen.run(&shared.rt, async move { core.tg_regenerate().await });
                    }
                });
                let port_ok = self.port.trim().parse::<u16>().is_ok_and(|p| p > 0);
                let secret_ok = self.secret.len() == 32 && self.secret.chars().all(|c| c.is_ascii_hexdigit());
                if !port_ok {
                    ui.label(RichText::new("Порт должен быть от 1 до 65535").color(BAD).size(12.5));
                } else if !secret_ok {
                    ui.label(RichText::new("Secret — ровно 32 hex-символа (0-9, a-f)").color(BAD).size(12.5));
                }
                let dirty = self.port.trim() != status.port.to_string() || self.secret != status.secret;
                if theme::primary_enabled(ui, port_ok && secret_ok && dirty && !self.save.busy(), "Сохранить").clicked() {
                    let core = shared.rt.core.clone();
                    let port = self.port.trim().parse::<u16>().unwrap_or(1443);
                    let secret = self.secret.to_lowercase();
                    self.save.run(&shared.rt, async move { core.tg_set_config(port, secret).await });
                }
            });
            ui.add_space(4.0);
            ui.label(RichText::new("Мост слушает только 127.0.0.1, если доступ из сети выключен.").color(TEXT_3).size(12.0));
        });
    }
}

impl TelegramPage {
    /// Settings editable while the service is not running: the bridge reads
    /// them from the settings file when it starts.
    fn offline_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::section(ui, "Настройки моста", Some("Мост работает внутри службы zapret2. Включите его переключателем выше — служба запустится сама, а ссылка для Telegram появится здесь."), |_| {}, |ui| {
            let s = shared.settings.clone();
            ui.label(theme::muted("Режим подключения").size(13.0));
            let mode = crate::engine::tgproxy::normalize_mode(&s.tgproxy_mode);
            if let Some(next) = theme::segmented(
                ui,
                mode,
                &[("auto", "Авто"), ("cfproxy", "Через Cloudflare"), ("direct", "Напрямую")],
            ) {
                shared.update_settings(|s| s.tgproxy_mode = next.to_owned());
            }
            ui.add_space(6.0);
            let mut lan = s.tgproxy_lan;
            ui.horizontal(|ui| {
                if theme::toggle(ui, &mut lan).changed() {
                    shared.update_settings(|s| s.tgproxy_lan = lan);
                }
                ui.label(theme::muted("Доступ из локальной сети (для телефона)").size(13.5));
            });
            ui.label(theme::faint(format!("Порт: {}", if s.tgproxy_port == 0 { 1443 } else { s.tgproxy_port })));
        });
    }
}

pub fn open_url(url: &str, shared: &mut Shared) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let result = std::process::Command::new(crate::platform::system32("rundll32.exe"))
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(0x0800_0000)
            .spawn();
        if let Err(error) = result {
            shared.err(format!("Не удалось открыть ссылку: {error}"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Err(error) = std::process::Command::new("xdg-open").arg(url).spawn() {
            shared.err(format!("Не удалось открыть ссылку: {error}"));
        }
    }
}
