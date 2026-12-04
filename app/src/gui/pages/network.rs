//! DNS and hosts: system DNS presets, smart DNS (optionally over DoH)
//! and the smart hosts file.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, FontWeight, Window};

use super::{busy, field, new_input, set_text, text_of, toggle};
use crate::platform::dns::{self, DnsStatus};
use crate::platform::settings::DnsScope;
use crate::platform::smart_hosts::{self, SmartHostsStatus, HOST_SOURCES};
use crate::shell::{Background, Shell, Slot};
use crate::theme::{self, color};

const SMART_DNS_CHANNEL: &str = "https://t.me/Inter_net_Helper";

pub struct State {
    dns: Option<DnsStatus>,
    dns_load: Slot<Result<DnsStatus, String>>,
    dns_apply: Slot<Result<DnsStatus, String>>,
    /// Provider id being applied, for the busy mark on its row.
    applying: Option<String>,
    hosts: Option<SmartHostsStatus>,
    hosts_job: Slot<Result<SmartHostsStatus, String>>,
    smart_primary: Entity<InputState>,
    smart_secondary: Entity<InputState>,
    smart_doh: Entity<InputState>,
    smart_filled: bool,
    /// The "DoH для сервисов" tab.
    pub doh: super::doh::State,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            dns: None,
            dns_load: Slot::default(),
            dns_apply: Slot::default(),
            applying: None,
            hosts: None,
            hosts_job: Slot::default(),
            smart_primary: new_input("Основной IP", window, cx),
            smart_secondary: new_input("Запасной IP", window, cx),
            smart_doh: new_input("https://…/dns-query", window, cx),
            smart_filled: false,
            doh: super::doh::State::new(window, cx),
        }
    }

    pub fn load(&mut self, bg: &Background) {
        if !self.dns_load.busy() {
            self.dns_load.run_blocking(bg, dns::get_dns_status);
        }
        self.hosts = Some(smart_hosts::status());
        self.doh.load(bg);
    }
}

/// Collects finished background work into the screen state.
fn poll(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    if let Some(result) = shell.network.dns_load.take() {
        match result {
            Ok(status) => shell.network.dns = Some(status),
            Err(error) => shell.err(error),
        }
    }
    if let Some(result) = shell.network.dns_apply.take() {
        shell.network.applying = None;
        match result {
            Ok(status) => {
                shell.network.dns = Some(status);
                shell.ok("Настройки DNS применены");
                shell.reload_settings();
                // Show what was actually saved (the IP may have come from
                // the DoH host name).
                shell.network.smart_filled = false;
            }
            Err(error) => shell.err(error),
        }
    }
    if let Some(result) = shell.network.hosts_job.take() {
        match result {
            Ok(status) => shell.network.hosts = Some(status),
            Err(error) => {
                shell.err(error);
                shell.network.hosts = Some(smart_hosts::status());
            }
        }
    }
    if !shell.network.smart_filled {
        shell.network.smart_filled = true;
        if let Some(entry) = shell
            .settings
            .custom_dns
            .iter()
            .find(|e| e.name == dns::SMART_DNS_NAME)
            .cloned()
        {
            set_text(&shell.network.smart_primary, entry.primary, window, cx);
            set_text(&shell.network.smart_secondary, entry.secondary, window, cx);
            set_text(&shell.network.smart_doh, entry.doh_template, window, cx);
        }
    }
}

pub fn render(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    poll(shell, window, cx);
    let mut page = div().flex().flex_col().gap_4();
    if !shell.elevated {
        page = page.child(theme::banner(
            "Нужны права администратора",
            "Менять DNS и файл hosts можно только с правами администратора.",
            theme::WARN,
        ));
    }
    page = page.child(super::tab_strip(
        shell,
        &[("DNS", None), ("Смарт DNS и ИИ", None), ("Умный hosts", None)],
        cx,
    ));
    match super::tab_of(shell) {
        0 => page.child(dns_card(shell, cx)),
        1 => page
            .child(super::doh::render(shell, window, cx))
            .child(smart_dns_card(shell, cx)),
        _ => page.child(hosts_card(shell, cx)),
    }
}

fn dns_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.network;
    let busy_now = state.dns_apply.busy();
    let scope = shell.settings.dns_scope;

    let mut scopes = theme::segments();
    for (value, label) in [(DnsScope::Full, "Вся система"), (DnsScope::Split, "Только заблокированные сайты")] {
        let mut segment = theme::segment(label, scope == value).id(("dns-scope", value as usize));
        if !busy_now && shell.elevated {
            segment = segment.on_click(cx.listener(move |shell, _, _, cx| {
                if shell.settings.dns_scope == value {
                    return;
                }
                shell.update_settings(|s| s.dns_scope = value);
                // Re-apply the active provider in the new scope.
                let provider = shell.settings.dns_provider.clone();
                let scope = if value == DnsScope::Split { "split" } else { "full" };
                shell.network.applying = Some(provider.clone());
                shell
                    .network
                    .dns_apply
                    .run_blocking(&shell.bg, move || dns::set_system_dns(&provider, Some(scope)));
                cx.notify();
            }));
        }
        scopes = scopes.child(segment);
    }

    let mut card = theme::card()
        .child(theme::header(
            "DNS",
            Some("Справочник адресов сайтов. Если провайдер подменяет адреса, сайты не открываются даже с обходом.".into()),
            None,
        ))
        .child(theme::setting_row(
            "Где действует",
            if scope == DnsScope::Split {
                "Только для заблокированных сайтов; банки и локальная сеть идут через DNS провайдера."
            } else {
                "DNS меняется на сетевом адаптере для всех приложений."
            },
            scopes,
        ));

    let Some(status) = &state.dns else {
        return card.child(if shell.preview {
            theme::faint("Предпросмотр: состояние DNS не запрашивается.").into_any_element()
        } else {
            busy("Читаем настройки DNS…").into_any_element()
        });
    };
    if !status.adapter_name.is_empty() {
        card = card.child(theme::faint(format!(
            "Адаптер: {} · сейчас: {}",
            status.adapter_name,
            if status.current_dns.is_empty() {
                "автоматически".to_owned()
            } else {
                status.current_dns.join(", ")
            }
        )));
    }
    for provider in &status.available_providers {
        // The smart DNS has its own card below.
        if provider.name.starts_with(dns::SMART_DNS_NAME) {
            continue;
        }
        let active = provider.id == status.active_provider_id
            || (provider.id == "system" && status.active_provider_id.is_empty());
        let applying = state.applying.as_deref() == Some(provider.id.as_str());
        let mut name = div().flex().items_center().gap_2().child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(provider.name.clone()),
        );
        if active {
            name = name.child(theme::pill("АКТИВЕН", theme::GOOD));
        }
        let addresses = if provider.primary == "DHCP" {
            provider.description.clone()
        } else {
            format!("{} — {} · {}", provider.description, provider.primary, provider.secondary)
        };
        let control = if applying {
            busy("Применяем…").into_any_element()
        } else if active {
            div().into_any_element()
        } else if busy_now || !shell.elevated {
            theme::disabled_button("Применить").into_any_element()
        } else {
            let id = provider.id.clone();
            theme::button("Применить")
                .id(gpui_kit::SharedString::from(format!("dns-{}", provider.id)))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    let id = id.clone();
                    shell.network.applying = Some(id.clone());
                    shell
                        .network
                        .dns_apply
                        .run_blocking(&shell.bg, move || dns::set_system_dns(&id, None));
                    cx.notify();
                }))
                .into_any_element()
        };
        card = card.child(
            theme::tile().child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(name)
                            .child(theme::faint(addresses)),
                    )
                    .child(div().flex_none().child(control)),
            ),
        );
    }
    let known = status.active_provider_id.is_empty()
        || status
            .available_providers
            .iter()
            .any(|p| p.id == status.active_provider_id);
    if !known {
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(color(theme::WARN))
                .child("Сейчас стоит DNS, которого больше нет в списке. Выберите другой или «По умолчанию»."),
        );
    }
    card
}

fn smart_dns_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.network;
    let saved = shell
        .settings
        .custom_dns
        .iter()
        .find(|e| e.name == dns::SMART_DNS_NAME);
    let active = saved.is_some_and(|e| shell.settings.dns_provider == format!("custom:{}", e.id));
    let with_doh = saved.is_some_and(|e| !e.doh_template.is_empty());
    let busy_now = state.dns_apply.busy();

    let apply = if busy_now && state.applying.is_none() {
        busy("Применяем и проверяем…").into_any_element()
    } else if busy_now || !shell.elevated {
        theme::disabled_button("Применить").into_any_element()
    } else {
        theme::primary_button("Применить")
            .id("smart-dns-apply")
            .on_click(cx.listener(|shell, _, _, cx| {
                let primary = text_of(&shell.network.smart_primary, cx);
                let secondary = text_of(&shell.network.smart_secondary, cx);
                let doh = text_of(&shell.network.smart_doh, cx);
                if primary.is_empty() && doh.is_empty() {
                    shell.err("Укажите IP-адрес сервера или адрес DoH");
                    return;
                }
                shell.network.applying = None;
                shell.network.dns_apply.run_blocking(&shell.bg, move || {
                    dns::apply_smart_dns(&primary, &secondary, &doh)
                });
                cx.notify();
            }))
            .into_any_element()
    };

    theme::card()
        .child(theme::header(
            "Смарт DNS для всей системы (через Windows)",
            Some("Запасной путь: смарт DNS ставится системным DNS Windows (DoH — только в Windows 11). Обычно хватает наборов выше: они работают и в Windows 10 и не трогают остальной DNS.".into()),
            active.then(|| {
                theme::pill(if with_doh { "АКТИВЕН · DoH" } else { "АКТИВЕН" }, theme::GOOD).into_any_element()
            }),
        ))
        .child(theme::setting_row(
            "Адреса сервера",
            "Основной и запасной IP. Запасной необязателен.",
            div()
                .flex()
                .gap_2()
                .child(field(&state.smart_primary, 150.0))
                .child(field(&state.smart_secondary, 150.0)),
        ))
        .child(theme::setting_row(
            "Адрес DoH",
            "Необязательно. Шифрует запросы, чтобы провайдер не подменял ответы. Нужна Windows 11. Если IP не указан, он берётся из этого адреса.",
            field(&state.smart_doh, 308.0),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(apply)
                .child(theme::faint("Свежие адреса:"))
                .child(
                    theme::link("t.me/Inter_net_Helper")
                        .id("smart-dns-channel")
                        .on_click(|_, _, cx| cx.open_url(SMART_DNS_CHANNEL)),
                ),
        )
        .child(theme::faint(
            "После применения программа проверяет, что сервер отвечает, и возвращает прежний DNS, если нет. Совет: режим «Только заблокированные сайты» оставит банки и локальную сеть на DNS провайдера.",
        ))
}

fn hosts_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.network;
    let status = state.hosts.clone().unwrap_or_else(smart_hosts::status);
    let working = state.hosts_job.busy();
    let can = shell.elevated && !working && !shell.preview;

    let switch = toggle("hosts-enabled", status.enabled, cx, move |shell, on, _| {
        if !can {
            return;
        }
        if on {
            shell
                .network
                .hosts_job
                .run(&shell.bg, smart_hosts::enable_smart_hosts());
        } else {
            shell
                .network
                .hosts_job
                .run_blocking(&shell.bg, smart_hosts::disable_smart_hosts);
        }
    });

    let mut card = theme::card()
        .child(theme::header(
            "Умный hosts",
            Some("Раз в сутки берёт у сообществ списки рабочих адресов и прописывает их в системный файл hosts.".into()),
            Some(switch.into_any_element()),
        ));
    if working {
        card = card.child(busy("Обновляем hosts…"));
    } else if status.enabled {
        card = card.child(theme::faint(format!(
            "Записей: {}{}",
            status.entry_count,
            status
                .last_update
                .map_or_else(String::new, |at| format!(" · обновлено {}", ago(at)))
        )));
    }
    if let Some(error) = &status.last_error {
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(color(theme::WARN))
                .child(error.clone()),
        );
    }

    card = card.child(theme::divider()).child(theme::caps("ИСТОЧНИКИ"));
    for source in HOST_SOURCES {
        let enabled = shell.settings.smart_hosts_sources.iter().any(|s| s == source.id);
        let id = source.id;
        let url = source.url;
        card = card.child(theme::setting_row(
            source.name,
            source.description,
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    theme::link("откуда")
                        .id(gpui_kit::SharedString::from(format!("hosts-url-{id}")))
                        .on_click(move |_, _, cx| cx.open_url(url)),
                )
                .child(toggle(
                    gpui_kit::SharedString::from(format!("hosts-source-{id}")),
                    enabled,
                    cx,
                    move |shell, on, _| {
                        let mut sources = shell.settings.smart_hosts_sources.clone();
                        sources.retain(|s| s != id);
                        if on {
                            sources.push(id.to_owned());
                        }
                        if sources.is_empty() {
                            shell.err("Выберите хотя бы один источник");
                            return;
                        }
                        shell.update_settings(|s| s.smart_hosts_sources = sources);
                        if smart_hosts::status().enabled && !shell.network.hosts_job.busy() {
                            shell
                                .network
                                .hosts_job
                                .run(&shell.bg, smart_hosts::refresh_smart_hosts());
                        }
                    },
                )),
        ));
    }

    card = card
        .child(theme::divider())
        .child(theme::setting_row(
            "Блокировка рекламы",
            "Добавить в hosts адреса рекламных и следящих сетей из тех же источников.",
            toggle(
                "hosts-adblock",
                shell.settings.smart_hosts_include_adblock,
                cx,
                |shell, on, _| {
                    shell.update_settings(|s| s.smart_hosts_include_adblock = on);
                    refresh_if_enabled(shell);
                },
            ),
        ))
        .child(theme::setting_row(
            "YouTube тормозит",
            "Уводит плеер с серверов видео, которые провайдер замедляет, на другие.",
            toggle(
                "hosts-youtube",
                shell.settings.youtube_throttle_enabled,
                cx,
                |shell, on, _| {
                    shell.update_settings(|s| s.youtube_throttle_enabled = on);
                    refresh_if_enabled(shell);
                },
            ),
        ));
    if status.enabled {
        let refresh = if can {
            theme::button("Обновить сейчас")
                .id("hosts-refresh")
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell
                        .network
                        .hosts_job
                        .run(&shell.bg, smart_hosts::refresh_smart_hosts());
                    cx.notify();
                }))
                .into_any_element()
        } else {
            theme::disabled_button("Обновить сейчас").into_any_element()
        };
        card = card.child(div().flex().child(refresh));
    }
    card
}

fn refresh_if_enabled(shell: &mut Shell) {
    if smart_hosts::status().enabled && !shell.network.hosts_job.busy() {
        shell
            .network
            .hosts_job
            .run(&shell.bg, smart_hosts::refresh_smart_hosts());
    }
}

fn ago(epoch: u64) -> String {
    let delta = crate::backend::now_epoch().saturating_sub(epoch);
    if delta < 60 {
        "только что".to_owned()
    } else if delta < 3600 {
        format!("{} мин назад", delta / 60)
    } else if delta < 86_400 {
        format!("{} ч назад", delta / 3600)
    } else {
        format!("{} дн назад", delta / 86_400)
    }
}
