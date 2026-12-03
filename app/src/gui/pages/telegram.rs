//! Telegram bridge: a local MTProto proxy that carries Telegram traffic
//! to its servers.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, ClipboardItem, Context, Entity, Window};

use super::{busy, field, new_input, set_text, text_of, toggle};
use crate::backend::Snapshot;
use crate::engine::{SupervisorState, TgProxyStatus};
use crate::shell::{Shell, Slot};
use crate::theme::{self, color};

pub struct State {
    port: Entity<InputState>,
    secret: Entity<InputState>,
    filled: bool,
    test: Slot<Result<u64, String>>,
    test_result: Option<Result<u64, String>>,
    regen: Slot<Result<String, String>>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            port: new_input("1443", window, cx),
            secret: new_input("32 hex-символа", window, cx),
            filled: false,
            test: Slot::default(),
            test_result: None,
            regen: Slot::default(),
        }
    }
}

pub fn render(
    shell: &mut Shell,
    snap: &Snapshot,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    if let Some(result) = shell.telegram.test.take() {
        shell.telegram.test_result = Some(result);
    }
    if let Some(result) = shell.telegram.regen.take() {
        match result {
            Ok(secret) => {
                set_text(&shell.telegram.secret, secret, window, cx);
                shell.ok("Новый secret создан. Обновите прокси в Telegram.");
            }
            Err(error) => shell.err(error),
        }
    }
    let status = match &snap.tg {
        Some(Ok(status)) => Some(status.clone()),
        _ => None,
    };
    if let (Some(status), false) = (&status, shell.telegram.filled) {
        shell.telegram.filled = true;
        set_text(&shell.telegram.port, status.port.to_string(), window, cx);
        set_text(&shell.telegram.secret, status.secret.clone(), window, cx);
    }

    let mut page = div().flex().flex_col().gap_4();
    if let Some(Err(error)) = &snap.tg {
        page = page.child(theme::banner(
            "Не удалось получить состояние моста",
            error.clone(),
            theme::BAD,
        ));
    }
    page = page.child(status_card(shell, status.as_ref(), cx));
    match &status {
        Some(status) => page
            .child(connection_card(shell, status, cx))
            .child(settings_card(shell, status, cx)),
        None => page.child(offline_card(shell, cx)),
    }
}

fn status_card(_shell: &Shell, status: Option<&TgProxyStatus>, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = status.map_or(SupervisorState::Stopped, |s| s.state);
    let on = matches!(state, SupervisorState::Running | SupervisorState::Starting);
    let (text, hex) = match state {
        SupervisorState::Running => ("Мост работает", theme::GOOD),
        SupervisorState::Starting => ("Запускаем…", theme::WARN),
        SupervisorState::Stopping => ("Останавливаем…", theme::WARN),
        SupervisorState::Error => ("Ошибка моста", theme::BAD),
        SupervisorState::Stopped => ("Мост выключен", theme::TEXT),
    };
    let switch = toggle("tg-enabled", on, cx, |shell, on, _| {
        let core = shell.core.clone();
        shell.bg.run(async move {
            if on {
                core.tg_start().await
            } else {
                core.tg_stop().await
            }
        });
    });

    let mut card = if state == SupervisorState::Running {
        theme::hero_card(theme::GOOD, 0.10)
    } else {
        theme::card()
    };
    let mut text_column = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(theme::caps("ЛОКАЛЬНЫЙ MTPROTO-МОСТ"))
        .child(theme::title(text, 24.0).text_color(color(hex)))
        .child(theme::muted(
            "Telegram подключается к прокси на этом компьютере, а мост сам доводит трафик до серверов Telegram. Работает вместе с основным обходом.",
        ));
    if let Some(status) = status {
        if state == SupervisorState::Running {
            text_column = text_column.child(theme::faint(format!(
                "Работает {} · порт {}",
                theme::format_uptime(status.uptime_secs),
                status.port
            )));
        }
        if let Some(error) = &status.last_error {
            text_column = text_column.child(
                div()
                    .text_size(px(13.0))
                    .text_color(color(theme::BAD))
                    .child(error.clone()),
            );
        }
    }
    card = card.child(
        div()
            .flex()
            .items_center()
            .gap_6()
            .child(text_column)
            .child(div().flex_none().child(switch)),
    );
    if let Some(status) = status {
        if status.telegram_unreachable {
            card = card.child(theme::banner(
                "Telegram сейчас недостижим",
                "Мост запущен, но серверы Telegram не отвечают ни по одному пути. Это ограничение сети провайдера, а не настроек моста. Мост продолжит попытки и восстановится сам.",
                theme::WARN,
            ));
        }
        if status.secret_rotated {
            card = card.child(theme::banner(
                "Secret моста изменился",
                "Сохранённый secret потерян, мост создал новый. Удалите старый прокси в Telegram и добавьте актуальный по ссылке ниже.",
                theme::WARN,
            ));
        } else if status.stale_secret_detected {
            card = card.child(theme::banner(
                "Клиент со старой ссылкой",
                "Telegram пытается подключиться со старым secret. Удалите старый прокси в настройках Telegram и добавьте актуальный.",
                theme::WARN,
            ));
        }
    }
    card
}

fn copy_row(
    label: &'static str,
    value: String,
    id: &'static str,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let copied = value.clone();
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(div().w(px(70.0)).flex_none().child(theme::faint(label)))
        .child(div().flex_1().min_w_0().child(theme::mono(value)))
        .child(
            theme::link("Копировать")
                .id(id)
                .on_click(cx.listener(move |shell, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    shell.ok("Скопировано");
                })),
        )
}

fn connection_card(shell: &Shell, status: &TgProxyStatus, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.telegram;
    let running = status.state == SupervisorState::Running;
    let test = if state.test.busy() {
        busy("Проверяем…").into_any_element()
    } else if running {
        theme::button("Проверить соединение")
            .id("tg-test")
            .on_click(cx.listener(|shell, _, _, cx| {
                let core = shell.core.clone();
                shell.telegram.test_result = None;
                shell
                    .telegram
                    .test
                    .run(&shell.bg, async move { core.tg_test().await });
                cx.notify();
            }))
            .into_any_element()
    } else {
        theme::disabled_button("Проверить соединение").into_any_element()
    };

    let host = status
        .lan_ip
        .clone()
        .filter(|_| status.lan_enabled)
        .unwrap_or_else(|| status.host.clone());
    let secret = if status.link_secret.is_empty() {
        status.secret.clone()
    } else {
        status.link_secret.clone()
    };

    let mut card = theme::card().child(theme::header(
        "Подключение Telegram",
        Some("Настройки → Продвинутые настройки → Тип подключения → Прокси → MTProto. Или просто откройте ссылку.".into()),
        Some(test),
    ));
    if let Some(result) = &state.test_result {
        card = card.child(match result {
            Ok(ms) => div()
                .text_size(px(13.5))
                .text_color(color(theme::GOOD))
                .child(format!("Мост работает, Telegram ответил за {ms} мс")),
            Err(error) => div()
                .text_size(px(13.5))
                .text_color(color(theme::BAD))
                .child(error.clone()),
        });
    }
    card = card
        .child(copy_row("Сервер", host, "tg-copy-host", cx))
        .child(copy_row("Порт", status.port.to_string(), "tg-copy-port", cx));
    card = if secret.is_empty() {
        card.child(theme::faint("Secret ещё не создан — включите мост."))
    } else {
        card.child(copy_row("Secret", secret, "tg-copy-secret", cx))
    };
    if !status.tg_link.is_empty() {
        let open = status.tg_link.clone();
        let copy = status.tg_link.clone();
        card = card.child(
            div()
                .flex()
                .gap_2()
                .pt_1()
                .child(
                    theme::primary_button("Открыть в Telegram")
                        .id("tg-open")
                        .on_click(move |_, _, cx| cx.open_url(&open)),
                )
                .child(
                    theme::button("Скопировать ссылку")
                        .id("tg-copy-link")
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            shell.ok("Ссылка скопирована");
                        })),
                ),
        );
    }
    card
}

fn mode_segments(
    current: &str,
    enabled: bool,
    cx: &mut Context<Shell>,
    pick: impl Fn(&mut Shell, &'static str) + Clone + 'static,
) -> impl IntoElement {
    let mode = crate::engine::tgproxy::normalize_mode(current);
    let mut segments = theme::segments();
    for (value, label) in [("auto", "Авто"), ("cfproxy", "Через Cloudflare"), ("direct", "Напрямую")] {
        let mut segment = theme::segment(label, mode == value).id(("tg-mode", value.len()));
        if enabled {
            let pick = pick.clone();
            segment = segment.on_click(cx.listener(move |shell, _, _, cx| {
                pick(shell, value);
                cx.notify();
            }));
        }
        segments = segments.child(segment);
    }
    segments
}

fn mode_hint(mode: &str) -> &'static str {
    match crate::engine::tgproxy::normalize_mode(mode) {
        "cfproxy" => "Сначала путь через Cloudflare, потом остальные. Помогает, когда прямые соединения режутся.",
        "direct" => "Только прямые соединения с Telegram, без Cloudflare.",
        _ => "Сам выбирает рабочий путь: через Cloudflare, напрямую или запасной.",
    }
}

fn settings_card(shell: &Shell, status: &TgProxyStatus, cx: &mut Context<Shell>) -> impl IntoElement {
    let stopped = matches!(status.state, SupervisorState::Stopped | SupervisorState::Error);
    let mut card = theme::card().child(theme::header("Настройки моста", None, None));
    if !stopped {
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(color(theme::WARN))
                .child("Чтобы менять настройки, сначала выключите мост."),
        );
    }
    let lan_now = status.lan_enabled;
    card = card
        .child(theme::setting_row(
            "Режим подключения",
            mode_hint(&status.mode),
            mode_segments(&status.mode, stopped, cx, |shell, mode| {
                let core = shell.core.clone();
                shell.bg.run(async move { core.tg_set_mode(mode.to_owned()).await });
            }),
        ))
        .child(theme::setting_row(
            "Доступ из локальной сети",
            "Мост будет слушать не только этот компьютер: можно подключить телефон из той же сети Wi-Fi.",
            toggle("tg-lan", lan_now, cx, move |shell, on, _| {
                if !stopped {
                    shell.err("Сначала выключите мост");
                    return;
                }
                let core = shell.core.clone();
                shell.bg.run(async move { core.tg_set_lan(on).await });
            }),
        ))
        .child(theme::setting_row(
            "Порт и secret",
            "Secret — ровно 32 hex-символа (0-9, a-f). После смены обновите прокси в Telegram.",
            div()
                .flex()
                .gap_2()
                .child(field(&shell.telegram.port, 84.0))
                .child(field(&shell.telegram.secret, 300.0)),
        ));

    let mut buttons = div().flex().gap_2();
    if stopped {
        buttons = buttons
            .child(
                theme::primary_button("Сохранить")
                    .id("tg-save")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let port = text_of(&shell.telegram.port, cx);
                        let secret = text_of(&shell.telegram.secret, cx).to_lowercase();
                        let Some(port) = port.parse::<u16>().ok().filter(|p| *p > 0) else {
                            shell.err("Порт должен быть от 1 до 65535");
                            return;
                        };
                        if secret.len() != 32 || !secret.chars().all(|c| c.is_ascii_hexdigit()) {
                            shell.err("Secret — ровно 32 hex-символа (0-9, a-f)");
                            return;
                        }
                        let core = shell.core.clone();
                        shell.bg.run(async move {
                            core.tg_set_config(port, secret).await?;
                            core.notify(crate::backend::NoticeKind::Success, "Настройки моста сохранены");
                            Ok(())
                        });
                    })),
            )
            .child(
                theme::button("Новый secret")
                    .id("tg-regen")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let core = shell.core.clone();
                        shell
                            .telegram
                            .regen
                            .run(&shell.bg, async move { core.tg_regenerate().await });
                        cx.notify();
                    })),
            );
    } else {
        buttons = buttons
            .child(theme::disabled_button("Сохранить"))
            .child(theme::disabled_button("Новый secret"));
    }
    card.child(buttons)
}

/// Shown while the service is not running: the bridge reads these values
/// from the settings file when it starts.
fn offline_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let settings = &shell.settings;
    let port = if settings.tgproxy_port == 0 { 1443 } else { settings.tgproxy_port };
    theme::card()
        .child(theme::header(
            "Настройки моста",
            Some("Мост работает внутри службы zapret2. Включите его переключателем выше: служба запустится сама, а ссылка для Telegram, порт и secret появятся здесь.".into()),
            None,
        ))
        .child(theme::setting_row(
            "Режим подключения",
            mode_hint(&settings.tgproxy_mode),
            mode_segments(&settings.tgproxy_mode, true, cx, |shell, mode| {
                shell.update_settings(|s| s.tgproxy_mode = mode.to_owned());
            }),
        ))
        .child(theme::setting_row(
            "Доступ из локальной сети",
            "Мост будет слушать не только этот компьютер: можно подключить телефон из той же сети Wi-Fi.",
            toggle("tg-lan-offline", settings.tgproxy_lan, cx, |shell, on, _| {
                shell.update_settings(|s| s.tgproxy_lan = on);
            }),
        ))
        .child(theme::faint(format!("Порт: {port}. Изменить порт и secret можно после первого запуска моста.")))
}
