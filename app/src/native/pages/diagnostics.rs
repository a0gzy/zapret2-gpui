use std::sync::atomic::Ordering;

use eframe::egui::{self, RichText};

use crate::engine::probes::ProbeMetric;
use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, BAD, GOOD, TEXT_2, WARN};
use crate::platform::doctor::DoctorReport;

const CLASSIFIER_TARGETS: &[(&str, &str)] = &[
    ("youtube", "YouTube"),
    ("discord", "Discord"),
    ("discord_voice", "Голос Discord"),
    ("telegram", "Telegram"),
    ("twitter", "X (Twitter)"),
];

#[derive(Default)]
pub struct DiagnosticsPage {
    custom_target: Option<String>,
    /// How many grid chains the generator history already holds.
    generator_tried: Option<usize>,
    ping_target: String,
    ping: Job<ProbeMetric>,
    ping_result: Option<ProbeMetric>,
    classify_domain: String,
    doctor: Job<DoctorReport>,
    doctor_result: Option<DoctorReport>,
    export: Job<Result<String, String>>,
}

impl DiagnosticsPage {
    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        if let Some(result) = self.ping.take() {
            self.ping_result = Some(result);
        }
        if let Some(report) = self.doctor.take() {
            self.doctor_result = Some(report);
        }
        if let Some(result) = self.export.take() {
            match result {
                Ok(path) => {
                    shared.ok(format!("Диагностический пакет сохранён: {path}"));
                    reveal(&path);
                }
                Err(error) => shared.err(error),
            }
        }

        self.probes_card(ui, shared);
        ui.add_space(12.0);
        self.autotune_card(ui, shared);
        ui.add_space(12.0);
        self.classifier_card(ui, shared);
        ui.add_space(12.0);
        self.ping_card(ui, shared);
        ui.add_space(12.0);
        ui.columns(2, |cols| {
            self.doctor_card(&mut cols[0], shared);
            self.export_card(&mut cols[1], shared);
        });
    }

    fn probes_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let probing = shared.snap.probing;
        let busy = shared.rt.core.probe_cycle_running();
        theme::section(
            ui,
            "Доступность сервисов",
            Some("DNS, TCP и HTTPS до каждого сервиса через текущее состояние обхода"),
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
                let r = shared.snap.report.clone();
                let rows = [
                    ("YouTube", "TLS 1.3 и загрузка начала страницы", &r.youtube),
                    ("Discord", "Шлюз gateway.discord.gg", &r.discord),
                    ("Голос Discord", "Регионы и UDP-каналы", &r.discord_voice),
                    ("Telegram", "Веб-версия и CDN", &r.telegram),
                    ("X (Twitter)", "Посты, API и медиа", &r.twitter),
                    ("Cloudflare", "Контрольная цель, должна работать всегда", &r.cloudflare),
                ];
                ui.columns(2, |cols| {
                    for (i, (name, hint, metric)) in rows.iter().enumerate() {
                        probe_tile(&mut cols[i % 2], name, hint, metric);
                    }
                });
                if r.youtube.status != crate::engine::probes::ProbeStatus::Checking {
                    ui.label(theme::faint(format!(
                        "Последняя проверка: {}",
                        theme::format_ago(r.timestamp)
                    )));
                }
            },
        );
    }

    /// Settings of "Создать свой конфиг": how many chains one run tries
    /// and whether chains from earlier runs are left out.
    fn generator_options(&mut self, ui: &mut egui::Ui, shared: &mut Shared, running: bool) {
        use crate::native::strategy_grid::History;
        use crate::native::strategy_mix;
        let core = shared.rt.core.clone();
        // The history file changes only through a generator run or the
        // reset below, so it is read once and again after either.
        if running {
            self.generator_tried = None;
        }
        let keys = strategy_mix::all_keys();
        let total = keys.len();
        let tried = *self.generator_tried.get_or_insert_with(|| {
            let history = History::load();
            keys.iter().filter(|key| history.tried.contains_key(*key)).count()
        });
        theme::divider(ui);
        ui.label(theme::muted("Создание своего конфига").size(13.0));
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::faint("Вариантов за прогон"));
                let limit = core.gen_limit.load(Ordering::SeqCst);
                if let Some(next) = theme::segmented(
                    ui,
                    limit,
                    &[(30, "30"), (60, "60"), (100, "100"), (500, "все")],
                ) {
                    core.gen_limit.store(next, Ordering::SeqCst);
                }
            });
            let mut skip = core.gen_skip_tried.load(Ordering::SeqCst);
            if theme::check(ui, &mut skip, RichText::new("Пропускать уже испробованные варианты").size(13.5))
                .on_hover_text("Программа помнит, какие варианты уже проверялись на этом компьютере, и в следующий раз берёт новые.")
                .changed()
            {
                core.gen_skip_tried.store(skip, Ordering::SeqCst);
            }
            ui.horizontal(|ui| {
                ui.label(theme::faint(format!("Испробовано {tried} из {total} вариантов набора.")));
                if tried > 0 && theme::link(ui, "Забыть историю").clicked() {
                    match History::clear() {
                        Ok(()) => {
                            self.generator_tried = None;
                            shared.ok("История проверенных вариантов очищена");
                        }
                        Err(error) => shared.err(format!("Не удалось очистить историю: {error}")),
                    }
                }
            });
        });
    }

    fn autotune_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let core = shared.rt.core.clone();
        let tune = core.tune_state();
        if self.custom_target.is_none() {
            self.custom_target = Some(shared.settings.autotune_custom_target.clone());
        }
        theme::card(ui, |ui| {
            theme::header(
                ui,
                "Подбор стратегии",
                Some("Движок по очереди запускается на каждой стратегии и проверяет YouTube, Discord и голос. Соединения во время проверки прерываются, в конце вернётся исходное состояние."),
                |_| {},
            );
            let busy = core.probe_cycle_running();
            ui.horizontal(|ui| {
                if tune.running {
                    if theme::primary(ui, "Показать ход проверки").clicked() {
                        core.set_tune_open(true);
                    }
                } else {
                    if theme::primary_enabled(ui, !busy, "Подобрать лучшую").clicked() {
                        shared.start_autotune();
                    }
                    if theme::button_enabled(ui, !busy, "Создать свой конфиг")
                        .on_hover_text("Собрать и проверить новые конфиги zapret2 по набору техник из blockcheck2. Примерно 5 секунд на вариант, настройки ниже.")
                        .clicked()
                    {
                        shared.start_generator();
                    }
                }
            });
            ui.add_space(4.0);

            let mut z1 = shared.settings.autotune_include_zapret1;
            if theme::check(
                ui,
                &mut z1,
                RichText::new("Проверять и стратегии zapret1 (Flowseal, движок winws)").size(13.5),
            )
            .on_hover_text("По умолчанию подбор проверяет только zapret2. Стратегии zapret1 идут после всех zapret2 и помечаются в результатах.")
            .changed()
            {
                shared.update_settings(|s| s.autotune_include_zapret1 = z1);
            }
            let mut fast = core.tune_fast.load(Ordering::SeqCst);
            if theme::check(ui, &mut fast, RichText::new("Останавливаться на первом идеальном результате").size(13.5))
                .changed()
            {
                core.tune_fast.store(fast, Ordering::SeqCst);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(theme::muted("Свой сайт для проверки").size(13.0));
                let target = self.custom_target.get_or_insert_with(String::new);
                let response = theme::input(ui, target, "например rutracker.org (необязательно)", 260.0);
                if response.lost_focus() {
                    let value = target.trim().to_owned();
                    if value != shared.settings.autotune_custom_target {
                        shared.update_settings(|s| s.autotune_custom_target = value);
                    }
                }
            });
            ui.label(theme::faint("Если указан, стратегия должна открывать и его. Подходит адрес сайта без https://."));
            self.generator_options(ui, shared, tune.running);
            if !tune.running && !tune.results.is_empty() {
                if let Some(winner) = tune.winner() {
                    ui.label(theme::faint(format!(
                        "Прошлый подбор: лучшая — {} ({} из {})",
                        winner.strategy_name,
                        winner.score,
                        tune.max_score()
                    )));
                }
            }
        });
    }

    fn classifier_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::section(
            ui,
            "Почему не открывается сайт?",
            Some("Проверяет, что мешает: ваш интернет, подмена адресов, блокировка по имени сайта или по IP. Идёт без обхода и занимает до полутора минут."),
            |_| {},
            |ui| {
                let busy = shared.rt.core.probe_cycle_running();
                ui.horizontal_wrapped(|ui| {
                    for (id, name) in CLASSIFIER_TARGETS {
                        if theme::button_enabled(ui, !busy, name).clicked() {
                            shared.classify = Some(((*id).to_owned(), (*name).to_owned()));
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    theme::input(ui, &mut self.classify_domain, "Свой домен, например example.com", 280.0);
                    let can = !busy && !self.classify_domain.trim().is_empty();
                    if theme::button_enabled(ui, can, "Проверить домен").clicked() {
                        let domain = self.classify_domain.trim().to_owned();
                        shared.classify = Some((domain.clone(), domain));
                    }
                });
                if busy {
                    ui.label(theme::faint("Сейчас идёт другая проверка. Дождитесь её окончания."));
                }
            },
        );
    }

    fn ping_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::section(
            ui,
            "Проверка любого сайта",
            Some("Полный путь: DNS, TCP-рукопожатие и ответ HTTPS — через текущее состояние обхода"),
            |_| {},
            |ui| {
                ui.horizontal(|ui| {
                    let response = theme::input(ui, &mut self.ping_target, "twitch.tv, rutracker.org…", 280.0);
                    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let can = !self.ping.busy() && !self.ping_target.trim().is_empty();
                    if (theme::button_enabled(ui, can, "Проверить").clicked() || enter) && can {
                        let core = shared.rt.core.clone();
                        let target = self.ping_target.trim().to_owned();
                        self.ping.run(&shared.rt, async move { core.diag.probe_custom(&target).await });
                    }
                    if self.ping.busy() {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                });
                if let Some(metric) = &self.ping_result {
                    ui.add_space(4.0);
                    theme::tile(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            theme::dot(ui, theme::status_color(metric.status));
                            ui.label(theme::strong(&metric.target));
                            ui.label(RichText::new(theme::status_text(metric.status)).color(theme::status_color(metric.status)));
                        });
                        ui.horizontal_wrapped(|ui| {
                            let ms = |v: Option<u64>| v.map_or_else(|| "—".to_owned(), |v| format!("{v} мс"));
                            ui.label(theme::faint(format!("DNS {}", ms(metric.dns_ms))));
                            ui.label(theme::faint(format!("· TCP {}", ms(metric.tcp_ms))));
                            ui.label(theme::faint(format!("· всего {}", ms(metric.latency_ms))));
                            if let Some(code) = metric.http_status {
                                ui.label(theme::faint(format!("· HTTP {code}")));
                            }
                            if let Some(ip) = &metric.ip_address {
                                ui.label(theme::faint(format!("· {ip}")));
                            }
                        });
                        if !metric.message.is_empty() {
                            ui.label(theme::muted(&metric.message).size(13.0));
                        }
                    });
                }
            },
        );
    }

    fn doctor_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::card(ui, |ui| {
            ui.set_min_height(170.0);
            ui.label(theme::title("Авто-доктор сети", 16.0));
            theme::paragraph(
                ui,
                "Закрывает зависшие процессы обхода, сбрасывает драйвер WinDivert, чистит кэш DNS и ARP, включает TCP Timestamps и проверяет интернет.",
            );
            ui.add_space(4.0);
            let running = self.doctor.busy();
            if theme::button_enabled(ui, !running && shared.elevated, "Запустить проверку и ремонт").clicked() {
                let core = shared.rt.core.clone();
                self.doctor.run(&shared.rt, async move {
                    let link = core.read_link().await;
                    let pid = link.status().and_then(|s| s.pid);
                    crate::platform::doctor::run_auto_doctor(pid, link.running()).await
                });
            }
            if running {
                theme::busy(ui, "Диагностика и починка…");
            }
            if let Some(report) = &self.doctor_result {
                ui.add_space(4.0);
                ui.label(RichText::new(&report.summary).color(if report.success { GOOD } else { WARN }));
                for step in &report.steps {
                    let color = match step.status.as_str() {
                        "ok" => GOOD,
                        "fixed" => theme::accent(ui),
                        "warn" => WARN,
                        _ => BAD,
                    };
                    ui.horizontal_wrapped(|ui| {
                        theme::dot(ui, color);
                        ui.label(RichText::new(&step.title).size(13.0));
                        ui.label(theme::faint(&step.message));
                    });
                }
            }
        });
    }

    fn export_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::card(ui, |ui| {
            ui.set_min_height(170.0);
            ui.label(theme::title("Диагностический пакет", 16.0));
            theme::paragraph(
                ui,
                "Соберёт журнал движка, настройки, активную стратегию и результаты проверок в один файл — его удобно приложить к сообщению об ошибке.",
            );
            ui.add_space(4.0);
            if theme::button_enabled(ui, !self.export.busy(), "Сохранить пакет").clicked() {
                let core = shared.rt.core.clone();
                self.export.run(&shared.rt, async move { export_bundle(&core).await });
            }
        });
    }
}

fn probe_tile(ui: &mut egui::Ui, name: &str, hint: &str, metric: &ProbeMetric) {
    theme::tile(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 110.0).max(120.0));
                ui.label(theme::strong(name).size(14.0));
                ui.label(theme::faint(hint));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let color = theme::status_color(metric.status);
                let ms = metric.latency_ms.map_or_else(String::new, |ms| format!("{ms} мс"));
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        theme::dot(ui, color);
                        ui.label(RichText::new(theme::status_text(metric.status)).color(color).size(13.0));
                    });
                    ui.label(RichText::new(ms).color(TEXT_2).size(12.5));
                });
            });
        });
    })
    .response
    .on_hover_text(&metric.message);
}

async fn export_bundle(core: &crate::native::backend::Core) -> Result<String, String> {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "zapret2-gui diagnostic bundle (native UI)");
    let _ = writeln!(out, "app_version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "generated_unix: {}", crate::native::backend::now_epoch());
    let _ = writeln!(out, "os: {} / {}", std::env::consts::OS, std::env::consts::ARCH);
    let _ = writeln!(
        out,
        "elevated: {}",
        crate::platform::privileges::is_elevated().unwrap_or(false)
    );
    let settings = crate::platform::settings::load_settings();
    let _ = writeln!(out, "\n----- settings -----");
    let _ = writeln!(out, "{}", serde_json::to_string_pretty(&settings).unwrap_or_default());
    let _ = writeln!(out, "\n----- supervisor -----");
    let link = core.read_link().await;
    let _ = writeln!(out, "{link:?}");
    let _ = writeln!(out, "\n----- probes (cached) -----");
    let _ = writeln!(
        out,
        "{}",
        serde_json::to_string_pretty(&core.diag.get_report()).unwrap_or_default()
    );
    let _ = writeln!(out, "\n----- engine logs -----");
    for entry in core.all_logs().await {
        let _ = writeln!(
            out,
            "[{}] [{}] {}",
            entry.timestamp,
            entry.level,
            entry.message.replace('\n', " ")
        );
    }
    let dir = std::env::var("USERPROFILE")
        .map(|home| std::path::PathBuf::from(home).join("Desktop"))
        .ok()
        .filter(|p| p.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .ok_or_else(|| "Не удалось выбрать папку для пакета".to_owned())?;
    let path = dir.join(format!(
        "zapret2-diagnostics-{}.txt",
        crate::native::backend::now_epoch()
    ));
    std::fs::write(&path, out).map_err(|e| format!("Не удалось сохранить пакет: {e}"))?;
    Ok(path.display().to_string())
}

fn reveal(path: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new(crate::platform::system32("explorer.exe"))
            .arg(format!("/select,{path}"))
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    let _ = path;
}
