use eframe::egui::{self, RichText};

use crate::engine::speedtest::SpeedtestResult;
use crate::engine::youtube_probe::{NodeVerdict, YoutubeCheckResult};
use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, BAD, GOOD, TEXT_2, TEXT_3, WARN};
use crate::platform::dns::{self, DnsStatus};
use crate::platform::settings::DnsScope;
use crate::platform::smart_hosts::{self, SmartHostsStatus, HOST_SOURCES};

#[derive(Default)]
pub struct NetworkPage {
    dns: Option<DnsStatus>,
    dns_load: Job<Result<DnsStatus, String>>,
    dns_apply: Job<Result<DnsStatus, String>>,
    applying: Option<String>,
    custom_name: String,
    custom_primary: String,
    custom_secondary: String,
    split_domain: String,
    smart_primary: String,
    smart_secondary: String,
    smart_doh: String,
    smart_loaded: bool,
    hosts: Option<SmartHostsStatus>,
    hosts_job: Job<Result<SmartHostsStatus, String>>,
    yt_check: Job<YoutubeCheckResult>,
    yt_result: Option<YoutubeCheckResult>,
    speed: Job<Result<SpeedtestResult, String>>,
    speed_result: Option<Result<SpeedtestResult, String>>,
}

impl NetworkPage {
    pub fn on_enter(&mut self, shared: &mut Shared) {
        if !self.dns_load.busy() {
            self.dns_load.run_blocking(&shared.rt, dns::get_dns_status);
        }
        self.hosts = Some(smart_hosts::status());
    }

    fn poll(&mut self, shared: &mut Shared) {
        if let Some(result) = self.dns_load.take() {
            match result {
                Ok(status) => self.dns = Some(status),
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.dns_apply.take() {
            self.applying = None;
            match result {
                Ok(status) => {
                    self.dns = Some(status);
                    shared.ok("Настройки DNS применены");
                    shared.reload_settings();
                    // Show what was actually saved (the IP may have come
                    // from the DoH host name).
                    if let Some(entry) = crate::platform::settings::load_settings()
                        .custom_dns
                        .into_iter()
                        .find(|e| e.name == dns::SMART_DNS_NAME)
                    {
                        self.smart_primary = entry.primary;
                        self.smart_secondary = entry.secondary;
                        self.smart_doh = entry.doh_template;
                    }
                }
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.hosts_job.take() {
            match result {
                Ok(status) => {
                    self.hosts = Some(status);
                    shared.reload_settings();
                }
                Err(error) => {
                    shared.err(error);
                    self.hosts = Some(smart_hosts::status());
                }
            }
        }
        if let Some(result) = self.yt_check.take() {
            self.yt_result = Some(result);
            self.hosts = Some(smart_hosts::status());
        }
        if let Some(result) = self.speed.take() {
            self.speed_result = Some(result);
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        if self.dns.is_none() && !self.dns_load.busy() {
            self.on_enter(shared);
        }
        self.poll(shared);
        self.dns_card(ui, shared);
        ui.add_space(12.0);
        self.smart_dns_card(ui, shared);
        ui.add_space(12.0);
        self.hosts_card(ui, shared);
        ui.add_space(12.0);
        ui.columns(2, |cols| {
            self.throttle_card(&mut cols[0], shared);
            self.speed_card(&mut cols[1], shared);
        });
    }

    /// Smart DNS: a resolver that answers with working (proxy) addresses
    /// for services closed from the user's side. It is stored as a custom
    /// DNS entry named [`dns::SMART_DNS_NAME`] and applied like any provider.
    fn smart_dns_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let saved = shared
            .settings
            .custom_dns
            .iter()
            .find(|e| e.name == dns::SMART_DNS_NAME)
            .cloned();
        if !self.smart_loaded {
            self.smart_loaded = true;
            if let Some(entry) = &saved {
                self.smart_primary = entry.primary.clone();
                self.smart_secondary = entry.secondary.clone();
                self.smart_doh = entry.doh_template.clone();
            }
        }
        let active_doh = saved.as_ref().is_some_and(|e| !e.doh_template.is_empty());
        let active = saved
            .as_ref()
            .is_some_and(|e| shared.settings.dns_provider == format!("custom:{}", e.id));
        let busy = self.dns_apply.busy();
        theme::card(ui, |ui| {
            theme::header(
                ui,
                "Смарт DNS",
                Some("DNS, который отдаёт рабочие адреса сервисов, закрытых для России с их стороны: ChatGPT, Spotify, Twitch и других. Обход zapret такое не лечит — тут помогает смарт DNS. Рабочие адреса часто меняются, свежие ищите в канале ниже."),
                |ui| {
                    if active {
                        theme::pill(ui, if active_doh { "АКТИВЕН · DoH" } else { "АКТИВЕН" }, GOOD);
                    }
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::muted("Адреса").size(13.0));
                theme::input(ui, &mut self.smart_primary, "Основной IP", 140.0);
                theme::input(ui, &mut self.smart_secondary, "Запасной IP (необязательно)", 200.0);
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::muted("DoH").size(13.0));
                theme::input(
                    ui,
                    &mut self.smart_doh,
                    "https://…/dns-query (необязательно)",
                    352.0,
                );
                let has_address =
                    !self.smart_primary.trim().is_empty() || !self.smart_doh.trim().is_empty();
                let can = !busy && shared.elevated && has_address;
                if theme::primary_enabled(ui, can, "Применить").clicked() {
                    let primary = self.smart_primary.trim().to_owned();
                    let secondary = self.smart_secondary.trim().to_owned();
                    let doh = self.smart_doh.trim().to_owned();
                    self.applying = None;
                    self.dns_apply.run_blocking(&shared.rt, move || {
                        dns::apply_smart_dns(&primary, &secondary, &doh)
                    });
                }
            });
            ui.label(theme::faint(
                "DoH шифрует запросы к смарт DNS, чтобы провайдер не подменял ответы. Работает в Windows 11. Если IP не указан, он берётся из адреса DoH. После применения программа проверяет, что сервер отвечает, и возвращает прежний DNS, если нет.",
            ));
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::faint("Где взять рабочие адреса:"));
                if theme::link(ui, "t.me/Inter_net_Helper").clicked() {
                    super::telegram::open_url(SMART_DNS_CHANNEL, shared);
                }
            });
            ui.label(theme::faint(
                "Совет: выберите выше «Только заблокированные сайты» — тогда смарт DNS работает только для них, а банки и локальная сеть идут через DNS провайдера.",
            ));
            if !shared.elevated {
                ui.label(RichText::new("Для смены DNS нужны права администратора.").color(WARN).size(13.0));
            }
        });
    }

    fn apply_dns(&mut self, shared: &Shared, provider: String, scope: Option<&'static str>) {
        self.applying = Some(provider.clone());
        self.dns_apply.run_blocking(&shared.rt, move || {
            dns::set_system_dns(&provider, scope)
        });
    }

    fn dns_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let loading = self.dns_load.busy();
        let busy = self.dns_apply.busy();
        theme::card(ui, |ui| {
            theme::header(
                ui,
                "DNS",
                Some("Справочник адресов сайтов. Если провайдер подменяет адреса, сайты не открываются даже с обходом."),
                |ui| {
                    if theme::button_enabled(ui, !loading, "Обновить").clicked() {
                        self.dns_load.run_blocking(&shared.rt, dns::get_dns_status);
                    }
                    if loading {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                },
            );
            {
                let Some(status) = self.dns.clone() else {
                    theme::busy(ui, "Определяем сетевой адаптер…");
                    return;
                };
                if !shared.screenshot_mode {
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::faint("Адаптер"));
                    ui.label(RichText::new(&status.adapter_name).color(TEXT_2).size(13.0));
                    ui.add_space(12.0);
                    ui.label(theme::faint("Сейчас"));
                    let current = if status.current_dns.is_empty() {
                        "автоматически (DHCP)".to_owned()
                    } else {
                        status.current_dns.join(", ")
                    };
                    ui.label(RichText::new(current).color(TEXT_2).size(13.0));
                    if status.split_dns_active {
                        theme::pill(ui, "SPLIT-DNS", GOOD);
                    }
                });
                }
                ui.add_space(6.0);

                let scope = shared.settings.dns_scope;
                ui.horizontal(|ui| {
                    ui.label(theme::muted("Где действует:").size(13.0));
                    if let Some(next) = theme::segmented(
                        ui,
                        scope,
                        &[
                            (DnsScope::Full, "Вся система"),
                            (DnsScope::Split, "Только заблокированные сайты"),
                        ],
                    ) {
                        let value = if next == DnsScope::Split { "split" } else { "full" };
                        let provider = status.active_provider_id.clone();
                        if provider == "system" || provider.is_empty() {
                            shared.update_settings(|s| s.dns_scope = next);
                        } else if !busy {
                            self.apply_dns(shared, provider, Some(value));
                        }
                    }
                });
                ui.label(theme::faint(match scope {
                    DnsScope::Full => "DNS меняется на сетевом адаптере для всех приложений.",
                    DnsScope::Split => "DNS меняется только для YouTube, Discord, соцсетей и заблокированных сайтов (NRPT). Банки и локальная сеть идут через DNS провайдера.",
                }));
                ui.add_space(8.0);

                let mut apply = None;
                let mut remove = None;
                for provider in &status.available_providers {
                    let active = provider.id == status.active_provider_id;
                    theme::tile(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 190.0).max(200.0));
                                ui.horizontal(|ui| {
                                    ui.label(theme::strong(&provider.name).size(14.0));
                                    if active {
                                        theme::pill(ui, "АКТИВЕН", GOOD);
                                    }
                                });
                                let ips = if provider.primary == "DHCP" {
                                    "адреса выдаёт роутер или провайдер".to_owned()
                                } else if provider.secondary == "-" || provider.secondary.is_empty() {
                                    provider.primary.clone()
                                } else {
                                    format!("{} · {}", provider.primary, provider.secondary)
                                };
                                ui.label(theme::faint(format!("{} — {}", provider.description, ips)));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if let Some(id) = provider.id.strip_prefix("custom:") {
                                    if theme::link(ui, "Удалить").clicked() {
                                        remove = Some(id.to_owned());
                                    }
                                }
                                if self.applying.as_deref() == Some(provider.id.as_str()) {
                                    ui.add(egui::Spinner::new().size(14.0));
                                } else if !active
                                    && theme::button_enabled(ui, !busy && shared.elevated, "Применить").clicked()
                                {
                                    apply = Some(provider.id.clone());
                                }
                            });
                        });
                    });
                    ui.add_space(2.0);
                }
                if let Some(id) = apply {
                    self.apply_dns(shared, id, None);
                }
                let known = status.active_provider_id.is_empty()
                    || status
                        .available_providers
                        .iter()
                        .any(|p| p.id == status.active_provider_id);
                if !known {
                    ui.label(
                        RichText::new("Сейчас стоит DNS, которого больше нет в списке. Выберите другой или «По умолчанию».")
                            .color(WARN)
                            .size(13.0),
                    );
                }
                if let Some(id) = remove {
                    self.dns_apply
                        .run_blocking(&shared.rt, move || dns::remove_custom_dns(&id));
                }
                if !shared.elevated {
                    ui.label(RichText::new("Для смены DNS нужны права администратора.").color(WARN).size(13.0));
                }

                ui.add_space(6.0);
                egui::CollapsingHeader::new(theme::strong("Свой DNS-сервер").size(14.0))
                    .id_salt("custom-dns")
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            theme::input(ui, &mut self.custom_name, "Название", 160.0);
                            theme::input(ui, &mut self.custom_primary, "Основной IP", 130.0);
                            theme::input(ui, &mut self.custom_secondary, "Запасной IP", 130.0);
                            let can = !self.custom_name.trim().is_empty()
                                && !self.custom_primary.trim().is_empty()
                                && !busy;
                            if theme::primary_enabled(ui, can, "Добавить").clicked() {
                                let (name, primary, secondary) = (
                                    self.custom_name.clone(),
                                    self.custom_primary.clone(),
                                    self.custom_secondary.clone(),
                                );
                                self.custom_name.clear();
                                self.custom_primary.clear();
                                self.custom_secondary.clear();
                                self.dns_apply.run_blocking(&shared.rt, move || {
                                    dns::add_custom_dns(&name, &primary, &secondary)
                                });
                            }
                        });
                    });
                egui::CollapsingHeader::new(theme::strong("Домены для режима «Только заблокированные»").size(14.0))
                    .id_salt("split-dns")
                    .show(ui, |ui| {
                        ui.label(theme::faint(format!(
                            "Встроенные: {}",
                            dns::SPLIT_DNS_NAMESPACES.join(", ")
                        )));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            theme::input(ui, &mut self.split_domain, "example.com", 220.0);
                            if theme::button_enabled(ui, !self.split_domain.trim().is_empty(), "Добавить").clicked() {
                                let domain = self.split_domain.trim().to_owned();
                                self.split_domain.clear();
                                match dns::add_split_dns_domain(&domain) {
                                    Ok(_) => shared.reload_settings(),
                                    Err(error) => shared.err(error),
                                }
                            }
                        });
                        let custom = shared.settings.dns_split_custom_domains.clone();
                        for domain in custom {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&domain).size(13.5));
                                if theme::link(ui, "Удалить").clicked() {
                                    match dns::remove_split_dns_domain(&domain) {
                                        Ok(_) => shared.reload_settings(),
                                        Err(error) => shared.err(error),
                                    }
                                }
                            });
                        }
                    });
            }
        });
    }

    fn hosts_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let busy = self.hosts_job.busy();
        let status = self.hosts.clone().unwrap_or_else(smart_hosts::status);
        theme::card(ui, |ui| {
            theme::header(
                ui,
                "Умный hosts",
                Some("Раз в сутки берёт у сообществ списки рабочих адресов и прописывает их в системный hosts. Ваши записи в hosts не трогаются."),
                |ui| {
                    let mut on = status.enabled;
                    if theme::toggle_enabled(ui, !busy && shared.elevated, &mut on).changed() {
                        if on {
                            self.hosts_job.run(&shared.rt, smart_hosts::enable_smart_hosts());
                        } else {
                            self.hosts_job.run_blocking(&shared.rt, smart_hosts::disable_smart_hosts);
                        }
                    }
                    if busy {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                },
            );
            {
                ui.horizontal_wrapped(|ui| {
                    if status.enabled {
                        theme::pill(ui, "ВКЛЮЧЁН", GOOD);
                    } else {
                        theme::pill(ui, "ВЫКЛЮЧЕН", TEXT_3);
                    }
                    let updated = status
                        .last_update
                        .map_or_else(|| "ещё не обновлялся".to_owned(), theme::format_ago);
                    ui.label(theme::faint(format!("Обновлён: {updated}")));
                    if status.entry_count > 0 {
                        ui.label(theme::faint(format!("· записей: {}", status.entry_count)));
                    }
                });
                if let Some(error) = &status.last_error {
                    ui.label(RichText::new(error).color(WARN).size(13.0));
                }
                ui.add_space(4.0);
                ui.label(theme::muted("Источники").size(13.0));
                let mut sources = shared.settings.smart_hosts_sources.clone();
                let mut changed = false;
                let mut open_url = None;
                for source in HOST_SOURCES {
                    let mut checked = sources.iter().any(|s| s == source.id);
                    let toggled = theme::check(ui, &mut checked, RichText::new(source.name).size(13.5))
                        .on_hover_text(source.url)
                        .changed();
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(26.0);
                        ui.label(theme::faint(source.description));
                        if theme::link(ui, "откуда").on_hover_text(source.url).clicked() {
                            open_url = Some(source.url);
                        }
                    });
                    if toggled {
                        changed = true;
                        if checked {
                            sources.push(source.id.to_owned());
                        } else {
                            sources.retain(|s| s != source.id);
                        }
                    }
                }
                if let Some(url) = open_url {
                    super::telegram::open_url(url, shared);
                }
                if changed {
                    if sources.is_empty() {
                        shared.err("Выберите хотя бы один источник");
                    } else if shared.update_settings(|s| s.smart_hosts_sources = sources) && status.enabled {
                        self.hosts_job.run(&shared.rt, smart_hosts::refresh_smart_hosts());
                    }
                }
                let mut adblock = shared.settings.smart_hosts_include_adblock;
                if theme::check(ui, &mut adblock, RichText::new("Блокировать рекламу и трекеры").size(13.5))
                    .on_hover_text("Добавляет записи 0.0.0.0 для рекламных доменов из тех же списков")
                    .changed()
                    && shared.update_settings(|s| s.smart_hosts_include_adblock = adblock)
                    && status.enabled
                {
                    self.hosts_job.run(&shared.rt, smart_hosts::refresh_smart_hosts());
                }
                ui.add_space(4.0);
                if status.enabled
                    && theme::button_enabled(ui, !busy, "Обновить сейчас").clicked()
                {
                    self.hosts_job.run(&shared.rt, smart_hosts::refresh_smart_hosts());
                }
                ui.label(theme::faint("Перед первым включением делается резервная копия hosts."));
            }
        });
    }

    fn throttle_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        let hosts_on = self.hosts.as_ref().is_some_and(|h| h.enabled);
        theme::card(ui, |ui| {
            ui.set_min_height(260.0);
            ui.label(theme::title("YouTube тормозит", 16.0));
            theme::paragraph(
                ui,
                "Если сайт открывается, а видео висит на низком качестве, провайдер может тормозить отдельные серверы видео. Их можно заблокировать в hosts, и плеер уйдёт на другие.",
            );
            ui.add_space(4.0);
            let mut lane = shared.settings.youtube_throttle_enabled;
            ui.horizontal(|ui| {
                if theme::toggle_enabled(ui, !self.hosts_job.busy(), &mut lane).changed()
                    && shared.update_settings(|s| s.youtube_throttle_enabled = lane)
                    && hosts_on
                {
                    self.hosts_job.run(&shared.rt, smart_hosts::refresh_smart_hosts());
                }
                ui.label(theme::muted("Блокировать медленные серверы видео").size(13.5));
            });
            if !hosts_on {
                ui.label(RichText::new("Блокировки живут в умном hosts — включите его выше.").color(WARN).size(12.5));
            }
            ui.add_space(6.0);
            let running = self.yt_check.busy();
            if theme::button_enabled(ui, !running, "Проверить видео").clicked() {
                self.yt_check
                    .run(&shared.rt, crate::engine::youtube_probe::run_youtube_throttle_check());
            }
            if running {
                theme::busy(ui, "Проверяем серверы видео, это может занять пару минут…");
            } else if let Some(result) = &self.yt_result {
                throttle_result(ui, result);
            }
        });
    }

    fn speed_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        theme::card(ui, |ui| {
            ui.set_min_height(260.0);
            ui.label(theme::title("Скорость YouTube", 16.0));
            theme::paragraph(
                ui,
                "Настоящий замер: качаем видеопоток с серверов googlevideo через текущее состояние обхода.",
            );
            ui.add_space(6.0);
            let running = self.speed.busy();
            if theme::button_enabled(ui, !running, "Начать тест").clicked() {
                self.speed
                    .run(&shared.rt, crate::engine::speedtest::run_youtube_speedtest());
            }
            if running {
                theme::busy(ui, "Загружаем видеопоток…");
                return;
            }
            match &self.speed_result {
                Some(Ok(result)) => {
                    ui.add_space(4.0);
                    let color = match result.quality_tier.as_str() {
                        "ready_4k" => GOOD,
                        "ready_1080p" => GOOD,
                        "ready_720p" => WARN,
                        _ => BAD,
                    };
                    ui.horizontal(|ui| {
                        ui.label(theme::title(format!("{:.1}", result.mbps), 30.0).color(color));
                        ui.label(theme::muted("Мбит/с"));
                    });
                    ui.label(theme::muted(&result.verdict).size(13.5));
                    ui.label(theme::faint(format!(
                        "{:.1} МБ за {:.1} с",
                        result.bytes_downloaded as f64 / 1_048_576.0,
                        result.duration_ms as f64 / 1000.0
                    )));
                    ui.add_space(4.0);
                    ui.label(theme::faint("4K ≥ 25 · 1440p ≥ 15 · 1080p ≥ 6 · 720p ≥ 2 Мбит/с"));
                }
                Some(Err(error)) => {
                    ui.label(RichText::new(error).color(BAD));
                }
                None => {}
            }
        });
    }
}

fn throttle_result(ui: &mut egui::Ui, result: &YoutubeCheckResult) {
    let (text, color) = match result.outcome {
        NodeVerdict::Fast => ("Все проверенные серверы работают быстро.", GOOD),
        NodeVerdict::Throttled => ("Нашлись тормозящие серверы видео.", WARN),
        NodeVerdict::Mixed => ("Нашлись серверы видео, которые не отвечают.", WARN),
        NodeVerdict::Unreachable => ("Серверы видео не ответили. Проверьте соединение.", BAD),
        NodeVerdict::Unknown => ("Не удалось проверить: YouTube не отдал данные видео.", TEXT_2),
    };
    ui.label(RichText::new(text).color(color).size(13.5));
    let throttled = result
        .nodes
        .iter()
        .filter(|n| n.verdict == NodeVerdict::Throttled)
        .count();
    let unreachable = result
        .nodes
        .iter()
        .filter(|n| n.verdict == NodeVerdict::Unreachable)
        .count();
    ui.label(theme::faint(format!(
        "Проверено серверов: {}, тормозит: {throttled}, не ответили: {unreachable}",
        result.nodes.len()
    )));
    if result.applied {
        ui.label(theme::faint(format!("Блокировки применены, в hosts: {}", result.blocked_now)));
    } else if !result.lane_enabled && throttled > 0 {
        ui.label(theme::faint("Проверка была диагностической: включите блокировку, чтобы применить."));
    }
    if let Some(error) = &result.apply_error {
        ui.label(RichText::new(format!("Не удалось применить: {error}")).color(BAD).size(12.5));
    }
    if let Some(node) = &result.mapping_node {
        ui.label(theme::faint(format!("Ваша нода по данным Google: {node}")));
    }
}

const SMART_DNS_CHANNEL: &str = "https://t.me/Inter_net_Helper";
