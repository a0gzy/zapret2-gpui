//! Home: the bypass switch, the strategy in use and service availability.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{div, pulsating_between, px, Animation, AnimationExt, Context, FontWeight};

use super::status_line;
use crate::backend::{engine_files_problem, Snapshot, ADMIN_TEXT};
use crate::engine::probes::{ProbeMetric, ProbeStatus};
use crate::engine::SupervisorState;
use crate::shell::{Page, Shell};
use crate::theme::{self, color};

pub fn render(shell: &mut Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let mut page = div().flex().flex_col().gap_4();
    if !shell.elevated {
        page = page.child(theme::banner("Нужны права администратора", ADMIN_TEXT, theme::WARN));
    }
    if !shell.preview {
        if let Some(problem) = engine_files_problem() {
            page = page.child(theme::banner("Движок не установлен", problem, theme::BAD));
        }
    }
    let update = shell.core.update_view();
    if let Some(info) = update.info.as_ref().filter(|info| info.update_available) {
        page = page.child(
            theme::hero_card(theme::accent(), 0.10).child(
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
                            .child(theme::title(format!("Доступна версия {}", info.latest_version), 15.0))
                            .child(theme::faint(format!("Установлена {}. Обновление ставится из настроек.", info.current_version))),
                    )
                    .child(
                        theme::primary_button("Обновить")
                            .id("home-update")
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.tabs.insert(Page::Settings, 2);
                                shell.go(Page::Settings, cx);
                            })),
                    ),
            ),
        );
    }
    page.child(state_card(shell, snap, cx))
        .child(
            div()
                .flex()
                .gap_4()
                .child(strategy_card(shell, snap, cx))
                .child(watchdog_card(shell, snap, cx)),
        )
        .child(services_card(shell, snap, cx))
}

fn state_card(shell: &Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = snap.link.state();
    let accent = theme::accent();
    let (headline, hint, hex) = match state {
        SupervisorState::Running => (
            "Обход включён",
            "Заблокированные сайты открываются через обход.".to_owned(),
            theme::GOOD,
        ),
        SupervisorState::Starting => ("Включаем…", "Запускаем службу и движок обхода.".to_owned(), theme::WARN),
        SupervisorState::Stopping => ("Выключаем…", "Останавливаем движок обхода.".to_owned(), theme::WARN),
        SupervisorState::Error => (
            "Ошибка обхода",
            "Движок не запустился. Подробности — в журнале.".to_owned(),
            theme::BAD,
        ),
        SupervisorState::Stopped => (
            "Обход выключен",
            "Заблокированные сайты сейчас могут не открываться. Нажмите круглую кнопку, чтобы включить обход.".to_owned(),
            theme::TEXT,
        ),
    };
    let running = state == SupervisorState::Running;
    let busy = matches!(state, SupervisorState::Starting | SupervisorState::Stopping);
    let ring = match state {
        SupervisorState::Running => theme::GOOD,
        SupervisorState::Error => theme::BAD,
        SupervisorState::Starting | SupervisorState::Stopping => theme::WARN,
        SupervisorState::Stopped => accent,
    };

    let mut power = div()
        .id("power")
        .size(px(108.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(54.0))
        .border_2()
        .border_color(color(ring))
        .bg(theme::tint(ring, if running { 0.18 } else { 0.07 }))
        .shadow(theme::glow(ring, if running { 0.45 } else { 0.18 }, if running { 34.0 } else { 20.0 }))
        .child(Icon::new(IconName::Power).size(px(42.0)).text_color(color(ring)));
    if !busy && !shell.preview {
        power = power
            .cursor_pointer()
            .hover(move |s| s.bg(theme::tint(ring, 0.28)))
            .on_click(cx.listener(move |shell, _, _, _| {
                let core = shell.core.clone();
                shell.bg.run(async move {
                    if running {
                        core.stop().await
                    } else {
                        core.start(None).await
                    }
                });
            }));
    }

    // A slow breathing halo while the bypass is on or changing state.
    let mut button_area = div().relative().size(px(132.0)).flex().items_center().justify_center();
    if running || busy {
        button_area = button_area.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size(px(132.0))
                .rounded(px(66.0))
                .border_1()
                .border_color(theme::tint(ring, 0.55))
                .with_animation(
                    if busy { "power-halo-busy" } else { "power-halo" },
                    Animation::new(Duration::from_millis(if busy { 900 } else { 2400 }))
                        .repeat()
                        .with_easing(pulsating_between(0.15, 0.95)),
                    |halo, delta| halo.opacity(delta),
                ),
        );
    }
    button_area = button_area.child(power);

    let mut text = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(theme::caps("СОСТОЯНИЕ"))
        .child(theme::title(headline, 32.0).text_color(color(hex)))
        .child(theme::muted(hint));
    if let (true, Some(status)) = (running, snap.link.status()) {
        text = text.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pt_1()
                .child(theme::pill(format!("РАБОТАЕТ {}", theme::format_uptime(status.uptime_secs).to_uppercase()), theme::GOOD)),
        );
    }

    let card = if running {
        theme::hero_card(theme::GOOD, 0.13)
    } else if state == SupervisorState::Error {
        theme::hero_card(theme::BAD, 0.10)
    } else {
        theme::hero_card(accent, 0.07)
    };
    card.child(
        div()
            .flex()
            .items_center()
            .gap_6()
            .child(text)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(button_area)
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(theme::TEXT_2))
                            .child(if running { "Выключить" } else { "Включить" }),
                    ),
            ),
    )
}

fn strategy_card(shell: &Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let active = snap.link.active_strategy().map(str::to_owned);
    let custom_run = snap.link.status().is_some_and(|s| s.active_custom_args);
    let id = active.clone().or_else(|| shell.settings.last_strategy_id.clone());
    let name = if snap.link.running() && custom_run {
        "Пробный конфиг подбора".to_owned()
    } else {
        id.as_deref()
            .map(|id| shell.strategy_name(id))
            .unwrap_or_else(|| "Не выбрана".to_owned())
    };
    let note = if snap.link.running() && active.is_some() {
        "работает сейчас"
    } else {
        "будет запущена при включении"
    };

    theme::card()
        .flex_1()
        .min_w_0()
        .child(theme::caps("СТРАТЕГИЯ"))
        .child(theme::title(name, 17.0))
        .child(theme::faint(note))
        .child(
            div()
                .flex()
                .gap_2()
                .pt_2()
                .child(
                    theme::primary_button("Подобрать")
                        .id("home-tune")
                        .on_click(cx.listener(|shell, _, _, cx| shell.go(Page::Tuning, cx))),
                )
                .child(
                    theme::button("Сменить")
                        .id("home-strategies")
                        .on_click(cx.listener(|shell, _, _, cx| shell.go(Page::Strategies, cx))),
                ),
        )
}

fn watchdog_card(shell: &Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let settings = &shell.settings;
    let (line, hex) = if settings.watchdog_enabled {
        (
            format!("Включён, проверка каждые {} мин", settings.watchdog_interval_minutes),
            theme::GOOD,
        )
    } else {
        ("Выключен".to_owned(), theme::TEXT_3)
    };
    let last = snap.watchdog.last_event.clone().unwrap_or_else(|| {
        "Сторож сам переключит стратегию, если провайдер изменит блокировки.".to_owned()
    });
    theme::card()
        .flex_1()
        .min_w_0()
        .child(theme::caps("СТОРОЖ"))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(theme::dot(hex))
                .child(theme::title(line, 15.0)),
        )
        .child(theme::muted(last))
        .child(
            div().flex().pt_1().child(
                theme::link("Настроить")
                    .id("home-watchdog")
                    .on_click(cx.listener(|shell, _, _, cx| shell.go(Page::Settings, cx))),
            ),
        )
}

fn services_card(shell: &Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let report = &snap.report;
    let tiles = [
        ("YouTube", &report.youtube),
        ("Discord", &report.discord),
        ("Голос Discord", &report.discord_voice),
        ("Telegram", &report.telegram),
    ];
    let mut row = div().flex().gap_3();
    for (name, metric) in tiles {
        row = row.child(service_tile(name, metric, snap.probing));
    }
    let check = if snap.probing {
        super::busy("Проверяем…").into_any_element()
    } else if shell.preview {
        theme::disabled_button("Проверить").into_any_element()
    } else {
        theme::button("Проверить")
            .id("home-probe")
            .on_click(cx.listener(|shell, _, _, _| {
                let core = shell.core.clone();
                shell.bg.handle.spawn(async move {
                    core.refresh_probes(false).await;
                });
            }))
            .into_any_element()
    };
    theme::card()
        .child(theme::header(
            "Доступность сервисов",
            Some("Проверка идёт через текущее состояние обхода.".into()),
            Some(check),
        ))
        .child(row)
}

fn service_tile(name: &'static str, metric: &ProbeMetric, probing: bool) -> impl IntoElement {
    let latency = metric
        .latency_ms
        .map_or_else(|| "—".to_owned(), |ms| format!("{ms} мс"));
    let status = if metric.status == ProbeStatus::Checking {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(theme::dot(theme::TEXT_3))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(color(theme::TEXT_3))
                    .child(if probing { "Проверяем" } else { "Не проверялось" }),
            )
    } else {
        status_line(metric.status)
    };
    theme::tile()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(status)
        .child(theme::faint(latency))
}
