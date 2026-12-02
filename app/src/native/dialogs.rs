//! Global dialogs that several pages open: auto-tune / config generator
//! and the block classifier. Both drive long cycles in
//! [`super::backend::Core`]; the dialogs only render progress and results.

use std::sync::atomic::Ordering;

use eframe::egui::{self, RichText};

use super::app::Shared;
use super::backend::{LogLevel, TuneKind, TunePhase, TuneState};
use super::jobs::Job;
use super::pages::Page;
use super::theme::{self, BAD, GOOD, TEXT_2, TEXT_3, WARN};
use crate::engine::block_classifier::{ClassifierStage, Diagnosis, DiagnosisClass};
use crate::engine::probes::{ProbeStatus, StrategyProbeResult};
use crate::engine::SupervisorState;
use crate::platform::process::LuaStrategy;

#[derive(Default)]
pub struct AutoTuneDialog {
    saved: Vec<String>,
    last_started: Option<std::time::Instant>,
}

impl AutoTuneDialog {
    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let core = shared.rt.core.clone();
        let tune = core.tune_state();
        if !tune.open {
            return;
        }
        if tune.running && self.last_started.is_none() {
            self.saved.clear();
            self.last_started = Some(std::time::Instant::now());
        } else if !tune.running {
            self.last_started = None;
        }
        let generate = tune.kind == TuneKind::Generate;
        let mut hide = false;
        let modal = theme::modal("autotune").show(ctx, |ui| {
            ui.set_width(640.0);
            ui.label(theme::title(
                if generate { "Автосоздание конфига" } else { "Автоподбор стратегии" },
                19.0,
            ));
            theme::paragraph(
                ui,
                if generate {
                    "Программа собирает конфиги zapret2 из разных техник обхода и проверяет каждый: YouTube, Discord и голос. Соединения во время проверки прерываются, в конце вернётся исходное состояние."
                } else {
                    "Движок по очереди запускается на каждой стратегии. Сначала быстрая проверка YouTube, потом точная проверка лучших в два замера. Соединения во время проверки прерываются, в конце вернётся исходное состояние."
                },
            );
            if let Some(target) = &tune.custom_target {
                ui.label(theme::faint(format!("Дополнительно проверяется ваш сайт: {target}")));
            }
            ui.add_space(8.0);

            if tune.running {
                progress(ui, &tune, shared);
                if !generate {
                    let mut fast = core.tune_fast.load(Ordering::SeqCst);
                    if theme::check(ui, &mut fast, RichText::new("Останавливаться на первом идеальном результате").size(13.5))
                        .changed()
                    {
                        core.tune_fast.store(fast, Ordering::SeqCst);
                    }
                }
            } else {
                self.summary(ui, &tune, shared, &mut hide);
            }

            ui.add_space(6.0);
            log_view(ui, &tune);
            if !tune.results.is_empty() {
                ui.add_space(6.0);
                egui::CollapsingHeader::new(theme::strong("Результаты").size(14.0))
                    .id_salt("tune-results-header")
                    .default_open(!tune.running)
                    .show(ui, |ui| {
                        self.results_table(ui, &tune, shared);
                    });
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if tune.running {
                    if theme::danger(ui, true, "Отменить").clicked() {
                        core.cancel_autotune();
                    }
                    if theme::button(ui, "Свернуть").clicked() {
                        hide = true;
                    }
                } else if theme::button(ui, "Закрыть").clicked() {
                    hide = true;
                }
            });
        });
        if hide || (modal.should_close() && !tune.running) {
            core.set_tune_open(false);
        }
    }

    fn summary(&mut self, ui: &mut egui::Ui, tune: &TuneState, shared: &mut Shared, hide: &mut bool) {
        if let Some(error) = &tune.error {
            ui.label(RichText::new(error).color(BAD));
            ui.add_space(6.0);
        }
        let generate = tune.kind == TuneKind::Generate;
        match tune.winner() {
            Some(winner) => {
                theme::banner(ui, GOOD, |ui| {
                    ui.label(theme::caps(if generate { "Лучший конфиг" } else { "Лучший результат" }));
                    ui.horizontal(|ui| {
                        ui.label(theme::title(&winner.strategy_name, 17.0));
                        engine_tag(ui, &winner.strategy_id, &shared.strategies);
                    });
                    ui.label(theme::muted(format!(
                        "{} из {} баллов{}",
                        winner.score,
                        tune.max_score(),
                        winner
                            .average_ping_ms
                            .map_or_else(String::new, |ms| format!(" · средний отклик {ms} мс"))
                    )));
                    ui.add_space(4.0);
                    if generate {
                        self.save_buttons(ui, tune, &winner, shared, hide);
                    } else {
                        let active = shared.snap.link.running()
                            && shared.snap.link.active_strategy() == Some(winner.strategy_id.as_str());
                        if active {
                            ui.label(RichText::new("Эта стратегия уже работает").color(GOOD));
                        } else if theme::primary(ui, "Включить эту стратегию").clicked() {
                            shared.start(Some(winner.strategy_id.clone()));
                            shared.reload_settings();
                            *hide = true;
                        }
                    }
                });
            }
            None if tune.error.is_none() => {
                ui.label(theme::strong(if tune.cancelled {
                    "Проверка остановлена"
                } else if generate {
                    "Рабочего конфига не нашлось"
                } else {
                    "Ни одна стратегия не прошла проверку"
                }));
                if tune.offer_classifier() {
                    theme::paragraph(ui, "Можно проверить, что именно блокирует провайдер.");
                    if theme::button(ui, "Понять причину").clicked() {
                        shared.classify = Some(("youtube".to_owned(), "YouTube".to_owned()));
                        *hide = true;
                    }
                }
                if !generate && !tune.cancelled && !shared.settings.autotune_include_zapret1 {
                    theme::paragraph(ui, "Можно включить в подбор стратегии zapret1 (Flowseal) в настройках подбора или попробовать автосоздание конфига.");
                }
            }
            None => {}
        }
    }

    /// Saves a generated config as a custom profile; returns its id.
    fn save_generated(
        &mut self,
        tune: &TuneState,
        result: &StrategyProbeResult,
        shared: &mut Shared,
    ) -> Option<String> {
        let config = tune.generated_args(&result.strategy_id)?.clone();
        let profile_id = format!("auto-{}-{}", config.id, crate::native::backend::now_epoch());
        let profile = LuaStrategy {
            id: profile_id.clone(),
            name: format!("Автоконфиг: {}", config.label),
            filename: String::new(),
            path: Default::default(),
            size_bytes: 0,
            description: format!(
                "Создан автоподбором: {} из {} баллов на вашем провайдере",
                result.score,
                tune.max_score()
            ),
            engine: "winws2".to_owned(),
            category: "custom".to_owned(),
            custom_args: Some(config.args),
        };
        match crate::platform::custom_profiles::save_custom_profile(profile) {
            Ok(()) => {
                self.saved.push(config.id);
                shared.reload_strategies();
                Some(profile_id)
            }
            Err(error) => {
                shared.err(error);
                None
            }
        }
    }

    fn save_buttons(
        &mut self,
        ui: &mut egui::Ui,
        tune: &TuneState,
        result: &StrategyProbeResult,
        shared: &mut Shared,
        hide: &mut bool,
    ) {
        if self.saved.contains(&result.strategy_id) {
            ui.label(RichText::new("Сохранён в «Свои конфиги»").color(GOOD).size(13.0));
            return;
        }
        ui.horizontal(|ui| {
            if theme::primary(ui, "Сохранить и включить").clicked() {
                if let Some(id) = self.save_generated(tune, result, shared) {
                    shared.start(Some(id));
                    shared.ok("Конфиг сохранён и включён");
                    *hide = true;
                }
            }
            if theme::button(ui, "Только сохранить").clicked()
                && self.save_generated(tune, result, shared).is_some()
            {
                shared.ok("Конфиг сохранён в «Свои конфиги»");
            }
        });
    }

    fn results_table(&mut self, ui: &mut egui::Ui, tune: &TuneState, shared: &mut Shared) {
        let ranked = tune.ranked();
        let custom = tune.custom_target.is_some();
        let generate = tune.kind == TuneKind::Generate && !tune.running;
        let mut save = None;
        egui::ScrollArea::vertical()
            .id_salt("tune-results")
            .max_height(220.0)
            .show(ui, |ui| {
                egui::Grid::new("tune-grid")
                    .num_columns(5 + usize::from(custom) + usize::from(generate))
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(theme::faint(if tune.kind == TuneKind::Generate { "Конфиг" } else { "Стратегия" }));
                        ui.label(theme::faint("YouTube"));
                        ui.label(theme::faint("Discord"));
                        ui.label(theme::faint("Голос"));
                        if custom {
                            ui.label(theme::faint("Свой сайт"));
                        }
                        ui.label(theme::faint("Баллы"));
                        if generate {
                            ui.label("");
                        }
                        ui.end_row();
                        for r in &ranked {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&r.strategy_name).size(13.5))
                                    .on_hover_text(r.error.clone().unwrap_or_default());
                                engine_tag(ui, &r.strategy_id, &shared.strategies);
                            });
                            status_cell(ui, r.youtube_status, r.youtube_ms);
                            status_cell(ui, r.discord_status, r.discord_ms);
                            status_cell(ui, r.voice_status, r.voice_ms);
                            if custom {
                                match r.custom_status {
                                    Some(status) => status_cell(ui, status, r.custom_ms),
                                    None => {
                                        ui.label("");
                                    }
                                }
                            }
                            let max = tune.max_score();
                            let color = if !r.engine_running {
                                BAD
                            } else if r.score == max {
                                GOOD
                            } else if r.score * 2 >= max {
                                WARN
                            } else {
                                TEXT_2
                            };
                            let text = if r.engine_running {
                                format!("{}/{max}", r.score)
                            } else {
                                "не запустилась".to_owned()
                            };
                            ui.label(RichText::new(text).color(color).size(13.0));
                            if generate {
                                if self.saved.contains(&r.strategy_id) {
                                    ui.label(RichText::new("сохранён").color(GOOD).size(12.5));
                                } else if r.engine_running && r.score > 0 && theme::link(ui, "Сохранить").clicked() {
                                    save = Some(r.clone());
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Some(result) = save {
            if self.save_generated(tune, &result, shared).is_some() {
                shared.ok("Конфиг сохранён в «Свои конфиги»");
            }
        }
    }
}

fn progress(ui: &mut egui::Ui, tune: &TuneState, shared: &Shared) {
    let phase = match tune.phase {
        TunePhase::Screen => "Шаг 1 из 2 · быстрая проверка YouTube",
        TunePhase::Final => "Шаг 2 из 2 · точная проверка лучших",
        TunePhase::Search => "Перебор вариантов",
        TunePhase::Verify => "Повторная проверка лучших",
    };
    ui.label(theme::strong(phase).size(14.0));
    let fraction = if tune.total == 0 {
        0.0
    } else {
        tune.index as f32 / tune.total as f32
    };
    ui.add(
        egui::ProgressBar::new(fraction)
            .desired_height(8.0)
            .corner_radius(4)
            .fill(theme::accent(ui)),
    );
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(14.0).color(theme::accent(ui)));
        let name = if tune.kind == TuneKind::Pick {
            shared.strategy_name(&tune.current)
        } else {
            tune.current.clone()
        };
        ui.label(theme::muted(format!("{} из {} · {}", tune.index, tune.total, name)));
    });
}

/// Live log of the cycle, newest at the bottom.
fn log_view(ui: &mut egui::Ui, tune: &TuneState) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(14, 16, 19))
        .stroke(egui::Stroke::new(1.0_f32, theme::BORDER))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("tune-log")
                .max_height(170.0)
                .stick_to_bottom(true)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    if tune.log.is_empty() {
                        ui.label(RichText::new("Готовимся…").monospace().color(TEXT_3));
                    }
                    for line in &tune.log {
                        let color = match line.level {
                            LogLevel::Good => GOOD,
                            LogLevel::Bad => BAD,
                            LogLevel::Info => TEXT_2,
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("{:02}:{:02}", line.secs / 60, line.secs % 60))
                                    .monospace()
                                    .color(TEXT_3),
                            );
                            ui.label(RichText::new(&line.text).size(12.5).color(color));
                        });
                    }
                });
        });
}

/// Marks zapret1 (winws) strategies, the rest is zapret2.
fn engine_tag(ui: &mut egui::Ui, id: &str, strategies: &[LuaStrategy]) {
    let winws = strategies
        .iter()
        .find(|s| s.id == id)
        .is_some_and(|s| s.engine == "winws");
    if winws {
        theme::pill(ui, "zapret1", WARN);
    }
}

fn status_cell(ui: &mut egui::Ui, status: ProbeStatus, ms: Option<u64>) {
    ui.horizontal(|ui| {
        theme::dot(ui, theme::status_color(status));
        let text = ms.map_or_else(|| "—".to_owned(), |ms| format!("{ms}"));
        ui.label(RichText::new(text).color(TEXT_2).size(12.5));
    });
}

// ----------------------------------------------------------------------
// Block classifier
// ----------------------------------------------------------------------

#[derive(Default)]
pub struct ClassifierDialog {
    target: Option<(String, String)>,
    job: Job<Result<Option<Diagnosis>, String>>,
    result: Option<Result<Option<Diagnosis>, String>>,
    dns: Job<Result<crate::platform::dns::DnsStatus, String>>,
    dns_done: bool,
}

impl ClassifierDialog {
    pub fn close(&mut self, core: &super::backend::Core) {
        self.target = None;
        core.set_classifier_open(false);
    }

    pub fn open(&mut self, target: String, name: String) {
        if self.job.busy() {
            return;
        }
        self.target = Some((target, name));
        self.result = None;
        self.dns_done = false;
    }

    pub fn show(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let Some((target, name)) = self.target.clone() else {
            return;
        };
        let core = shared.rt.core.clone();
        if let Some(result) = self.job.take() {
            self.result = Some(result);
        }
        if let Some(result) = self.dns.take() {
            match result {
                Ok(_) => self.dns_done = true,
                Err(error) => shared.err(error),
            }
        }
        core.set_classifier_open(true);
        let mut close = false;
        let running = self.job.busy();
        let modal = theme::modal("classifier").show(ctx, |ui| {
            ui.set_width(540.0);
            ui.label(theme::title("Почему не открывается", 19.0));
            ui.label(theme::muted(&name));
            ui.add_space(8.0);

            if running {
                let stage = match core.classifier_stage() {
                    Some(ClassifierStage::Control) | None => "Проверяю, работает ли интернет вообще…",
                    Some(ClassifierStage::Resolve) => "Сравниваю адреса сайта у провайдера и в защищённой справке…",
                    Some(ClassifierStage::SysPath) => "Проверяю, как сайт открывается обычным путём…",
                    Some(ClassifierStage::Addresses) => "Проверяю, отвечает ли сервер сайта напрямую…",
                    Some(ClassifierStage::Tls) => "Проверяю соединение с настоящим именем сайта…",
                    Some(ClassifierStage::Verdict) => "Ставлю диагноз…",
                };
                theme::busy(ui, stage);
                ui.add_space(10.0);
                if theme::button(ui, "Отменить").clicked() {
                    core.cancel_classifier();
                }
                return;
            }

            match self.result.clone() {
                None => {
                    let link = &shared.snap.link;
                    let text = if link.state() == SupervisorState::Running {
                        match link.active_strategy().filter(|_| !link.status().is_some_and(|s| s.active_custom_args)) {
                            Some(id) => format!(
                                "Проверим, что мешает открыть {name}. На время проверки обход выключится — обычно до полутора минут. Потом он сам вернётся на стратегию «{}».",
                                shared.strategy_name(id)
                            ),
                            None => format!("Проверим, что мешает открыть {name}. На время проверки обход выключится — обычно до полутора минут, потом он вернётся сам."),
                        }
                    } else {
                        format!("Проверим, что мешает открыть {name}. Обычно это занимает до полутора минут.")
                    };
                    theme::paragraph(ui, text);
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if theme::primary(ui, "Проверить").clicked() {
                            let core = core.clone();
                            let (target, name) = (target.clone(), name.clone());
                            self.job.run(&shared.rt, async move { core.classify(target, Some(name)).await });
                        }
                        if theme::button(ui, "Отмена").clicked() {
                            close = true;
                        }
                    });
                }
                Some(Err(error)) => {
                    ui.label(RichText::new(error).color(BAD));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if theme::button(ui, "Повторить").clicked() {
                            self.result = None;
                        }
                        if theme::button(ui, "Закрыть").clicked() {
                            close = true;
                        }
                    });
                }
                Some(Ok(None)) => {
                    ui.label(theme::muted("Проверка отменена."));
                    ui.add_space(10.0);
                    if theme::button(ui, "Закрыть").clicked() {
                        close = true;
                    }
                }
                Some(Ok(Some(diagnosis))) => {
                    let (title, body, color) = verdict(&diagnosis);
                    ui.label(theme::faint("Проверка шла без обхода: мы смотрели, что провайдер делает с обычным соединением."));
                    ui.add_space(4.0);
                    theme::banner(ui, color, |ui| {
                        ui.label(theme::title(title, 16.0));
                        theme::paragraph(ui, body.replace("{target}", &diagnosis.target_name));
                    });
                    if diagnosis.partial_mode {
                        ui.label(theme::faint("Точность снижена: защищённая справка адресов была недоступна."));
                    }
                    egui::CollapsingHeader::new(RichText::new("Подробности").size(13.0))
                        .id_salt("classifier-details")
                        .show(ui, |ui| {
                            let d = &diagnosis.details;
                            let mut lines = vec![
                                format!("ctrl_alive: {}", d.ctrl_alive),
                                format!("sys_addrs: {}", d.sys_addrs.join(", ")),
                                format!("ref_addrs: {}", d.ref_addrs.join(", ")),
                                format!("ref_evidence_grade: {}; corroborated: {}", d.ref_evidence_grade, d.ref_corroborated),
                                format!("deadline_hit: {}", d.deadline_hit),
                                format!("cert_valid: {:?} {}", d.cert_valid, d.cert_subject.clone().unwrap_or_default()),
                                format!("sys_https: {}", d.sys_https.join(" / ")),
                            ];
                            lines.extend(d.addr_outcomes.iter().cloned());
                            for line in lines {
                                ui.label(RichText::new(line).monospace().color(TEXT_3));
                            }
                        });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        match diagnosis.class {
                            DiagnosisClass::Dns if !self.dns_done => {
                                if theme::primary_enabled(ui, !self.dns.busy() && shared.elevated, "Поставить защищённый DNS").clicked() {
                                    self.dns.run_blocking(&shared.rt, || {
                                        crate::platform::dns::set_system_dns("cloudflare", Some("full"))
                                    });
                                }
                            }
                            DiagnosisClass::Sni => {
                                if theme::primary(ui, "Автоподбор ещё раз").clicked() {
                                    shared.start_autotune();
                                    close = true;
                                }
                                if theme::button(ui, "Открыть стратегии").clicked() {
                                    shared.nav = Some(Page::Strategies);
                                    close = true;
                                }
                            }
                            _ => {}
                        }
                        if theme::button(ui, "Повторить").clicked() {
                            self.result = None;
                        }
                        if theme::button(ui, "Понятно").clicked() {
                            close = true;
                        }
                    });
                    if self.dns_done {
                        ui.label(RichText::new("Защищённый DNS поставлен. Проверьте сайт ещё раз.").color(GOOD).size(13.0));
                    }
                }
            }
        });
        if close || (modal.should_close() && !running) {
            self.target = None;
            core.set_classifier_open(false);
        }
    }
}

fn verdict(d: &Diagnosis) -> (&'static str, &'static str, egui::Color32) {
    match d.class {
        DiagnosisClass::Open => (
            "Сайт открывается и без обхода — блокировки нет",
            "Если у вас он не открывался, дело не в провайдере. Перезапустите браузер; если не поможет, сохраните диагностический пакет и напишите в поддержку.",
            GOOD,
        ),
        DiagnosisClass::Dns => (
            "Провайдер подменяет адреса сайтов",
            "Сайт работает, но ваш интернет ведёт к нему по фальшивому адресу. Лечится сменой DNS на защищённый — одна кнопка ниже.",
            WARN,
        ),
        DiagnosisClass::Sni => (
            "Провайдер режет соединение по имени сайта",
            "Сервер доступен, но как только соединение называет настоящее имя сайта, провайдер его обрывает. С этим и работает обход — просто ни одна готовая стратегия сейчас не подошла.",
            WARN,
        ),
        DiagnosisClass::Ip => (
            "До серверов сайта не достучаться напрямую",
            "Соединение умирает до начала разговора по всем адресам сайта. Обход здесь не поможет: он меняет вид трафика, а не ваш адрес. Нужен VPN или прокси.",
            BAD,
        ),
        DiagnosisClass::ServerDown => (
            "Сайт сломан сам, это не блокировка",
            "Мы дозвонились до настоящего сервера {target}, а он отвечает ошибкой. Остаётся подождать, пока его починят.",
            TEXT_2,
        ),
        DiagnosisClass::NoNetwork => (
            "Похоже, не работает сам интернет",
            "Не ответил ни один контрольный сервер. Проверьте Wi-Fi, кабель и роутер, потом повторите проверку.",
            BAD,
        ),
        DiagnosisClass::Unknown => (
            "Не удалось понять причину",
            "Проверки дали противоречивую картину. Попробуйте ещё раз; если повторится, сохраните диагностический пакет и напишите в поддержку.",
            TEXT_2,
        ),
    }
}
