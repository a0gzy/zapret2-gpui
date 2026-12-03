//! Diagnostics: service availability, a check of any site, YouTube speed,
//! the network auto-doctor and the diagnostic bundle.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, FontWeight, Window};

use super::{busy, field, new_input, status_line, text_of};
use crate::backend::{Core, Snapshot};
use crate::engine::probes::{ProbeMetric, ProbeStatus};
use crate::engine::speedtest::SpeedtestResult;
use crate::engine::youtube_probe::{NodeVerdict, YoutubeCheckResult};
use crate::platform::doctor::DoctorReport;
use crate::shell::{Shell, Slot};
use crate::theme::{self, color};

pub struct State {
    ping_target: Entity<InputState>,
    ping: Slot<ProbeMetric>,
    ping_result: Option<ProbeMetric>,
    speed: Slot<Result<SpeedtestResult, String>>,
    speed_result: Option<Result<SpeedtestResult, String>>,
    throttle: Slot<YoutubeCheckResult>,
    throttle_result: Option<YoutubeCheckResult>,
    doctor: Slot<DoctorReport>,
    doctor_result: Option<DoctorReport>,
    export: Slot<Result<String, String>>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            ping_target: new_input("example.com", window, cx),
            ping: Slot::default(),
            ping_result: None,
            speed: Slot::default(),
            speed_result: None,
            throttle: Slot::default(),
            throttle_result: None,
            doctor: Slot::default(),
            doctor_result: None,
            export: Slot::default(),
        }
    }
}

fn poll(shell: &mut Shell) {
    let state = &mut shell.diagnostics;
    if let Some(result) = state.ping.take() {
        state.ping_result = Some(result);
    }
    if let Some(result) = state.speed.take() {
        state.speed_result = Some(result);
    }
    if let Some(result) = state.throttle.take() {
        state.throttle_result = Some(result);
    }
    if let Some(report) = state.doctor.take() {
        state.doctor_result = Some(report);
    }
    if let Some(result) = shell.diagnostics.export.take() {
        match result {
            Ok(path) => shell.ok(format!("Диагностический пакет сохранён: {path}")),
            Err(error) => shell.err(error),
        }
    }
}

pub fn render(
    shell: &mut Shell,
    snap: &Snapshot,
    _window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    poll(shell);
    let page = div().flex().flex_col().gap_4().child(super::tab_strip(
        shell,
        &[("Сервисы", None), ("YouTube", None), ("Ремонт и отчёт", None)],
        cx,
    ));
    match super::tab_of(shell) {
        0 => page
            .child(probes_card(shell, snap, cx))
            .child(ping_card(shell, cx)),
        1 => page.child(youtube_card(shell, cx)),
        _ => page
            .child(doctor_card(shell, cx))
            .child(export_card(shell, cx)),
    }
}

fn probes_card(shell: &Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let report = &snap.report;
    let rows = [
        ("YouTube", "TLS 1.3 и загрузка начала страницы", &report.youtube),
        ("Discord", "Шлюз gateway.discord.gg", &report.discord),
        ("Голос Discord", "Регионы и UDP-каналы", &report.discord_voice),
        ("Telegram", "Веб-версия и CDN", &report.telegram),
        ("X (Twitter)", "Посты, API и медиа", &report.twitter),
        ("Cloudflare", "Контрольная цель, должна работать всегда", &report.cloudflare),
    ];
    let blocked = snap.probing || shell.core.probe_cycle_running() || shell.preview;
    let check = if snap.probing {
        busy("Проверяем…").into_any_element()
    } else if blocked {
        theme::disabled_button("Проверить").into_any_element()
    } else {
        theme::button("Проверить")
            .id("diag-probe")
            .on_click(cx.listener(|shell, _, _, _| {
                let core = shell.core.clone();
                shell.bg.handle.spawn(async move {
                    core.refresh_probes(true).await;
                });
            }))
            .into_any_element()
    };

    let mut grid = div().flex().flex_col().gap_3();
    for pair in rows.chunks(3) {
        let mut line = div().flex().gap_3();
        for (name, hint, metric) in pair {
            let latency = metric
                .latency_ms
                .map_or_else(|| "—".to_owned(), |ms| format!("{ms} мс"));
            line = line.child(
                theme::tile()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(*name),
                    )
                    .child(theme::faint(*hint))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(status_line(metric.status))
                            .child(theme::faint(latency)),
                    ),
            );
        }
        grid = grid.child(line);
    }

    let mut card = theme::card()
        .child(theme::header(
            "Доступность сервисов",
            Some("DNS, TCP и HTTPS до каждого сервиса через текущее состояние обхода.".into()),
            Some(check),
        ))
        .child(grid);
    if report.youtube.status != ProbeStatus::Checking && report.timestamp > 0 {
        let delta = crate::backend::now_epoch().saturating_sub(report.timestamp);
        card = card.child(theme::faint(if delta < 60 {
            "Последняя проверка: только что".to_owned()
        } else {
            format!("Последняя проверка: {} мин назад", delta / 60)
        }));
    }
    card
}

fn ping_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.diagnostics;
    let button = if state.ping.busy() {
        busy("Проверяем…").into_any_element()
    } else if shell.preview {
        theme::disabled_button("Проверить сайт").into_any_element()
    } else {
        theme::button("Проверить сайт")
            .id("diag-ping")
            .on_click(cx.listener(|shell, _, _, cx| {
                let target = text_of(&shell.diagnostics.ping_target, cx);
                if target.is_empty() {
                    shell.err("Введите адрес сайта");
                    return;
                }
                let core = shell.core.clone();
                shell
                    .diagnostics
                    .ping
                    .run(&shell.bg, async move { core.diag.probe_custom(&target).await });
                cx.notify();
            }))
            .into_any_element()
    };
    let mut card = theme::card().child(theme::setting_row(
        "Проверить любой сайт",
        "DNS, TCP и HTTPS до сайта через текущее состояние обхода. Адрес без https://.",
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(field(&state.ping_target, 240.0))
            .child(button),
    ));
    if let Some(metric) = &state.ping_result {
        let ms = |v: Option<u64>| v.map_or_else(|| "—".to_owned(), |v| format!("{v} мс"));
        let mut details = format!(
            "DNS {} · TCP {} · всего {}",
            ms(metric.dns_ms),
            ms(metric.tcp_ms),
            ms(metric.latency_ms)
        );
        if let Some(code) = metric.http_status {
            details.push_str(&format!(" · HTTP {code}"));
        }
        if let Some(ip) = &metric.ip_address {
            details.push_str(&format!(" · {ip}"));
        }
        let mut tile = theme::tile()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(metric.target.clone()),
                    )
                    .child(status_line(metric.status)),
            )
            .child(theme::faint(details));
        if !metric.message.is_empty() {
            tile = tile.child(theme::muted(metric.message.clone()));
        }
        card = card.child(tile);
    }
    card
}

fn youtube_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.diagnostics;
    let speed = if state.speed.busy() {
        busy("Измеряем скорость…").into_any_element()
    } else if shell.preview {
        theme::disabled_button("Измерить скорость").into_any_element()
    } else {
        theme::button("Измерить скорость")
            .id("diag-speed")
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.diagnostics.speed_result = None;
                shell
                    .diagnostics
                    .speed
                    .run(&shell.bg, crate::engine::speedtest::run_youtube_speedtest());
                cx.notify();
            }))
            .into_any_element()
    };
    let throttle = if state.throttle.busy() {
        busy("Проверяем серверы видео…").into_any_element()
    } else if shell.preview {
        theme::disabled_button("Проверить серверы").into_any_element()
    } else {
        theme::button("Проверить серверы")
            .id("diag-throttle")
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.diagnostics.throttle_result = None;
                shell.diagnostics.throttle.run(
                    &shell.bg,
                    crate::engine::youtube_probe::run_youtube_throttle_check(),
                );
                cx.notify();
            }))
            .into_any_element()
    };

    let mut card = theme::card()
        .child(theme::header(
            "YouTube",
            Some("Скорость загрузки видео через текущее состояние обхода и поиск серверов, которые провайдер замедляет.".into()),
            None,
        ))
        .child(theme::setting_row(
            "Скорость видео",
            "Скачивает файл плеера с сайта YouTube и проверяет, отвечает ли сервер видео. Прямых ссылок на видео YouTube больше не выдаёт, поэтому это оценка, а не замер самого ролика.",
            speed,
        ));
    if let Some(result) = &state.speed_result {
        card = card.child(match result {
            Ok(r) => theme::tile()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(theme::title(format!("{:.1} Мбит/с", r.speed_mbps.max(r.mbps)), 20.0))
                        .child(theme::pill(
                            r.resolution_tier.clone(),
                            if r.success { theme::GOOD } else { theme::WARN },
                        )),
                )
                .child(theme::muted(r.message.clone())),
            Err(error) => theme::tile().child(
                div()
                    .text_size(px(13.5))
                    .text_color(color(theme::BAD))
                    .child(error.clone()),
            ),
        });
    }
    card = card.child(theme::setting_row(
        "Тормозящие серверы",
        "Проверяет серверы видео по одному. Найденные медленные блокируются, если в «DNS и hosts» включено «YouTube тормозит».",
        throttle,
    ));
    if let Some(result) = &state.throttle_result {
        let (text, hex) = match result.outcome {
            NodeVerdict::Fast => ("Все проверенные серверы работают быстро.", theme::GOOD),
            NodeVerdict::Throttled => ("Нашлись тормозящие серверы видео.", theme::WARN),
            NodeVerdict::Mixed => ("Нашлись серверы видео, которые не отвечают.", theme::WARN),
            NodeVerdict::Unreachable => ("Серверы видео не ответили. Проверьте соединение.", theme::BAD),
            NodeVerdict::Unknown => ("Не удалось проверить: YouTube не отдал данные видео.", theme::TEXT_2),
        };
        let throttled = result.nodes.iter().filter(|n| n.verdict == NodeVerdict::Throttled).count();
        let unreachable = result.nodes.iter().filter(|n| n.verdict == NodeVerdict::Unreachable).count();
        let mut tile = theme::tile()
            .child(div().text_size(px(13.5)).text_color(color(hex)).child(text))
            .child(theme::faint(format!(
                "Проверено серверов: {}, тормозит: {throttled}, не ответили: {unreachable}",
                result.nodes.len()
            )));
        if result.applied {
            tile = tile.child(theme::faint(format!("Блокировки применены, в hosts: {}", result.blocked_now)));
        } else if !result.lane_enabled && throttled > 0 {
            tile = tile.child(theme::faint("Проверка была диагностической: включите «YouTube тормозит», чтобы применить."));
        }
        if let Some(error) = &result.apply_error {
            tile = tile.child(
                div()
                    .text_size(px(12.5))
                    .text_color(color(theme::BAD))
                    .child(format!("Не удалось применить: {error}")),
            );
        }
        card = card.child(tile);
    }
    card
}

fn doctor_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.diagnostics;
    let button = if state.doctor.busy() {
        busy("Диагностика и починка…").into_any_element()
    } else if !shell.elevated || shell.preview {
        theme::disabled_button("Запустить проверку и ремонт").into_any_element()
    } else {
        theme::button("Запустить проверку и ремонт")
            .id("diag-doctor")
            .on_click(cx.listener(|shell, _, _, cx| {
                let core = shell.core.clone();
                shell.diagnostics.doctor.run(&shell.bg, async move {
                    let link = core.read_link().await;
                    let pid = link.status().and_then(|s| s.pid);
                    crate::platform::doctor::run_auto_doctor(pid, link.running()).await
                });
                cx.notify();
            }))
            .into_any_element()
    };
    let mut card = theme::card()
        .flex_1()
        .min_w_0()
        .child(theme::header(
            "Авто-доктор сети",
            Some("Закрывает зависшие процессы обхода, проверяет драйвер WinDivert, чистит кэш DNS и ARP, включает TCP Timestamps и проверяет интернет.".into()),
            None,
        ))
        .child(div().flex().child(button));
    if let Some(report) = &state.doctor_result {
        card = card.child(
            div()
                .text_size(px(13.5))
                .text_color(color(if report.success { theme::GOOD } else { theme::WARN }))
                .child(report.summary.clone()),
        );
        for step in &report.steps {
            let hex = match step.status.as_str() {
                "ok" => theme::GOOD,
                "fixed" => theme::accent(),
                "warn" => theme::WARN,
                _ => theme::BAD,
            };
            card = card.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(div().pt(px(5.0)).child(theme::dot(hex)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.0)).child(step.title.clone()))
                            .child(theme::faint(step.message.clone())),
                    ),
            );
        }
    }
    card
}

fn export_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let button = if shell.diagnostics.export.busy() {
        busy("Собираем пакет…").into_any_element()
    } else if shell.preview {
        theme::disabled_button("Сохранить пакет").into_any_element()
    } else {
        theme::button("Сохранить пакет")
            .id("diag-export")
            .on_click(cx.listener(|shell, _, _, cx| {
                let core = shell.core.clone();
                shell
                    .diagnostics
                    .export
                    .run(&shell.bg, async move { export_bundle(&core).await });
                cx.notify();
            }))
            .into_any_element()
    };
    theme::card()
        .flex_1()
        .min_w_0()
        .child(theme::header(
            "Диагностический пакет",
            Some("Соберёт журнал движка, настройки, активную стратегию и результаты проверок в один файл на рабочем столе. Его удобно приложить к сообщению об ошибке.".into()),
            None,
        ))
        .child(div().flex().child(button))
}

async fn export_bundle(core: &Core) -> Result<String, String> {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "zapret2 diagnostic bundle (gpui UI)");
    let _ = writeln!(out, "app_version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "generated_unix: {}", crate::backend::now_epoch());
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
        crate::backend::now_epoch()
    ));
    std::fs::write(&path, out).map_err(|e| format!("Не удалось сохранить пакет: {e}"))?;
    Ok(path.display().to_string())
}
