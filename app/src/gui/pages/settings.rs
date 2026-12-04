//! Settings: how the bypass behaves, maintenance, appearance.

use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context};

use super::{busy, toggle};
use crate::backend::{NoticeKind, Snapshot};
use crate::engine::SupervisorState;
use crate::instance;
use crate::platform::conflicts::ConflictItem;
use crate::platform::windivert_common::{WindivertDriverStatus, WindivertRepairResult};
use crate::shell::{Background, Shell, Slot};
use crate::theme::{self, color};

#[derive(Default)]
pub struct State {
    autostart: Option<bool>,
    autostart_job: Slot<Result<bool, String>>,
    conflicts: Option<Vec<ConflictItem>>,
    conflicts_job: Slot<Vec<ConflictItem>>,
    resolve_job: Slot<Result<usize, String>>,
    driver: Option<WindivertDriverStatus>,
    driver_job: Slot<WindivertDriverStatus>,
    repair_job: Slot<WindivertRepairResult>,
}

impl State {
    pub fn load(&mut self, bg: &Background) {
        if self.autostart.is_none() && !self.autostart_job.busy() {
            self.autostart_job
                .run_blocking(bg, || Ok(crate::platform::autostart::is_autostart_enabled()));
        }
    }
}

fn poll(shell: &mut Shell) {
    if let Some(result) = shell.settings_page.autostart_job.take() {
        match result {
            Ok(on) => shell.settings_page.autostart = Some(on),
            Err(error) => shell.err(error),
        }
    }
    if let Some(list) = shell.settings_page.conflicts_job.take() {
        shell.settings_page.conflicts = Some(list);
    }
    if let Some(result) = shell.settings_page.resolve_job.take() {
        match result {
            Ok(count) => {
                shell.ok(format!("Устранено конфликтов: {count}"));
                shell.settings_page.conflicts = Some(Vec::new());
            }
            Err(error) => shell.err(error),
        }
    }
    if let Some(status) = shell.settings_page.driver_job.take() {
        shell.settings_page.driver = Some(status);
    }
    if let Some(result) = shell.settings_page.repair_job.take() {
        if result.outcome == "failed" {
            shell.err(result.message);
        } else {
            shell.ok(result.message);
        }
        shell.settings_page.driver = None;
    }
}

/// Restarts a running engine so a start-time setting takes effect.
fn restart_for_setting(shell: &Shell) {
    let core = shell.core.clone();
    shell.bg.run(async move {
        if core.restart_if_running().await? {
            core.notify(NoticeKind::Info, "Обход перезапущен с новыми настройками");
        }
        Ok(())
    });
}

pub fn render(shell: &mut Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    poll(shell);
    let page = div().flex().flex_col().gap_4().child(super::tab_strip(
        shell,
        &[("Обход", None), ("Обслуживание", None), ("Программа", None)],
        cx,
    ));
    match super::tab_of(shell) {
        0 => page.child(filters_card(shell, cx)).child(behaviour_card(shell, snap, cx)),
        1 => page.child(maintenance_card(shell, snap, cx)),
        _ => page
            .child(updates_card(shell, cx))
            .child(appearance_card(shell, cx))
            .child(app_card(shell, cx)),
    }
}

fn behaviour_card(shell: &Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let s = &shell.settings;
    let mut intervals = theme::segments();
    for (value, label) in [(5u64, "5 мин"), (10, "10 мин"), (15, "15 мин"), (30, "30 мин"), (60, "1 час")] {
        intervals = intervals.child(
            theme::segment(label, s.watchdog_interval_minutes == value)
                .id(("watchdog-interval", value as usize))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.update_settings(|s| s.watchdog_interval_minutes = value);
                    cx.notify();
                })),
        );
    }
    let mut card = theme::card()
        .child(theme::header("Работа обхода", None, None))
        .child(theme::setting_row(
            "Сторож стратегий",
            "Регулярно проверяет YouTube и Discord через текущую стратегию. Если две проверки подряд показали просадку, сам подбирает и включает рабочую.",
            toggle("set-watchdog", s.watchdog_enabled, cx, |shell, on, _| {
                shell.update_settings(|s| s.watchdog_enabled = on);
            }),
        ));
    if s.watchdog_enabled {
        card = card.child(theme::setting_row(
            "Проверять каждые",
            match snap.watchdog.last_check {
                Some(at) => {
                    let delta = crate::backend::now_epoch().saturating_sub(at);
                    format!("Последняя проверка сторожа: {} мин назад", delta / 60)
                }
                None => "Сторож ещё не проверял.".to_owned(),
            },
            intervals,
        ));
    }
    card.child(theme::divider())
        .child(theme::setting_row(
            "Сама добавляет заблокированные сайты",
            "Программа замечает сайты, которые перестали открываться, и добавляет их в обход (файл list-auto.txt).",
            toggle("set-autolist", s.auto_hostlist_enabled, cx, |shell, on, _| {
                shell.update_settings(|s| s.auto_hostlist_enabled = on);
                restart_for_setting(shell);
            }),
        ))
        .child(theme::setting_row(
            "Режим QUIC → TCP",
            "Отключает QUIC (UDP/443), пока обход включён: браузеры сразу идут через TCP и не виснут на сломанном QUIC провайдера.",
            toggle("set-quic", s.quic_to_tcp, cx, |shell, on, _| {
                shell.update_settings(|s| s.quic_to_tcp = on);
                restart_for_setting(shell);
            }),
        ))
        .child(theme::setting_row(
            "Скрытый драйвер",
            "Запускает драйвер обхода под другим именем, чтобы античиты игр не ругались на WinDivert. Нужен, только если игра не запускается с включённым обходом.",
            toggle("set-monkey", s.monkey_driver, cx, |shell, on, _| {
                shell.update_settings(|s| s.monkey_driver = on);
                restart_for_setting(shell);
            }),
        ))
        .child(theme::setting_row(
            "Подробный журнал движка",
            "Движок пишет в журнал каждый обработанный пакет. Только для диагностики: журнал растёт очень быстро.",
            toggle("set-debug", s.engine_debug, cx, |shell, on, _| {
                shell.update_settings(|s| s.engine_debug = on);
                restart_for_setting(shell);
            }),
        ))
}

fn maintenance_card(shell: &Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.settings_page;
    let can = shell.elevated && !shell.preview;
    let stopped = !matches!(
        snap.link.state(),
        SupervisorState::Running | SupervisorState::Starting | SupervisorState::Stopping
    );

    // Conflicting tools.
    let scanning = state.conflicts_job.busy() || state.resolve_job.busy();
    let mut conflict_buttons = div().flex().gap_2();
    if scanning {
        conflict_buttons = conflict_buttons.child(busy("Проверяем…"));
    } else {
        let found = state.conflicts.as_ref().is_some_and(|c| !c.is_empty());
        if found && can {
            conflict_buttons = conflict_buttons.child(
                theme::danger_button("Закрыть их")
                    .id("set-conflicts-resolve")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let core = shell.core.clone();
                        shell.settings_page.resolve_job.run(&shell.bg, async move {
                            let pid = core.read_link().await.status().and_then(|s| s.pid);
                            tokio::task::spawn_blocking(move || {
                                crate::platform::conflicts::resolve_all_conflicts_excluding(pid)
                            })
                            .await
                            .map_err(|e| e.to_string())?
                        });
                        cx.notify();
                    })),
            );
        }
        conflict_buttons = conflict_buttons.child(if shell.preview {
            theme::disabled_button("Найти").into_any_element()
        } else {
            theme::button("Найти")
                .id("set-conflicts-scan")
                .on_click(cx.listener(|shell, _, _, cx| {
                    let core = shell.core.clone();
                    shell.settings_page.conflicts_job.run(&shell.bg, async move {
                        let pid = core.read_link().await.status().and_then(|s| s.pid);
                        tokio::task::spawn_blocking(move || {
                            crate::platform::conflicts::scan_conflicts_excluding(pid)
                        })
                        .await
                        .unwrap_or_default()
                    });
                    cx.notify();
                }))
                .into_any_element()
        });
    }

    let mut card = theme::card()
        .child(theme::header("Обслуживание", None, None))
        .child(theme::setting_row(
            "Мешающие программы",
            "GoodbyeDPI, zapret от Flowseal и похожие утилиты занимают драйвер WinDivert и не дают обходу работать.",
            conflict_buttons,
        ));
    match &state.conflicts {
        Some(list) if list.is_empty() => {
            card = card.child(
                div()
                    .text_size(px(13.0))
                    .text_color(color(theme::GOOD))
                    .child("Мешающих программ не найдено."),
            );
        }
        Some(list) => {
            for item in list {
                card = card.child(
                    div()
                        .text_size(px(13.0))
                        .text_color(color(theme::WARN))
                        .child(format!("• {} — {}", item.name, item.description)),
                );
            }
        }
        None => {}
    }

    // Stray engine processes.
    card = card.child(theme::setting_row(
        "Зависшие процессы",
        "Завершить потерянные процессы winws, если программа зависла или обход не выключается.",
        if shell.preview {
            theme::disabled_button("Очистить").into_any_element()
        } else {
            theme::button("Очистить")
                .id("set-stray")
                .on_click(cx.listener(|shell, _, _, _| {
                    let core = shell.core.clone();
                    shell.bg.run(async move {
                        let pid = core.read_link().await.status().and_then(|s| s.pid);
                        let count = tokio::task::spawn_blocking(move || {
                            crate::platform::process::kill_stray_winws2_processes(pid)
                        })
                        .await
                        .unwrap_or(0);
                        if count == 0 {
                            core.notify(NoticeKind::Info, "Зависших процессов не найдено");
                        } else {
                            core.notify(
                                NoticeKind::Success,
                                format!("Завершено зависших процессов: {count}"),
                            );
                        }
                        Ok(())
                    });
                }))
                .into_any_element()
        },
    ));

    // WinDivert driver.
    let driver_busy = state.driver_job.busy() || state.repair_job.busy();
    let mut driver_buttons = div().flex().gap_2();
    if driver_busy {
        driver_buttons = driver_buttons.child(busy("Работаем с драйвером…"));
    } else {
        driver_buttons = driver_buttons.child(if stopped && can {
            theme::danger_button("Сбросить")
                .id("set-driver-reset")
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.settings_page.repair_job.run_blocking(
                        &shell.bg,
                        crate::platform::windivert::repair_windivert_driver,
                    );
                    cx.notify();
                }))
                .into_any_element()
        } else {
            theme::disabled_button("Сбросить").into_any_element()
        });
        driver_buttons = driver_buttons.child(if shell.preview {
            theme::disabled_button("Проверить").into_any_element()
        } else {
            theme::button("Проверить")
                .id("set-driver-check")
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.settings_page.driver_job.run_blocking(
                        &shell.bg,
                        crate::platform::windivert::check_windivert_driver,
                    );
                    cx.notify();
                }))
                .into_any_element()
        });
    }
    card = card.child(theme::setting_row(
        "Драйвер WinDivert",
        "Сброс останавливает службу драйвера и чистит её регистрацию. Помогает, когда обход не стартует с ошибкой драйвера. Сначала выключите обход.",
        driver_buttons,
    ));
    if let Some(status) = &state.driver {
        let running = snap.link.state() == SupervisorState::Running;
        let (text, hex) = if running && status.state == "not_installed" {
            ("Обход запущен, драйвер работает.".to_owned(), theme::GOOD)
        } else {
            let hex = match status.state.as_str() {
                "ok" | "not_installed" => theme::GOOD,
                "check_failed" => theme::TEXT_2,
                _ => theme::WARN,
            };
            (status.message.clone(), hex)
        };
        card = card.child(div().text_size(px(13.0)).text_color(color(hex)).child(text));
    }
    card
}

fn appearance_card(_shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let current = theme::accent();
    let mut swatches = div().flex().gap_2();
    for (value, name, hex) in theme::ACCENTS {
        let active = hex == current;
        swatches = swatches.child(
            div()
                .id(("accent", hex as usize))
                .size(px(28.0))
                .rounded(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .border_2()
                .border_color(if active { color(theme::TEXT).into() } else { theme::tint(hex, 0.0) })
                .child(div().size(px(18.0)).rounded(px(9.0)).bg(color(hex)))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.update_settings(|s| s.accent_color = Some(value.to_owned()));
                    theme::apply(Some(value), cx);
                    shell.ok(format!("Цвет акцента: {name}"));
                    cx.notify();
                })),
        );
    }
    theme::card()
        .child(theme::header("Оформление", None, None))
        .child(theme::setting_row(
            "Цвет акцента",
            "Тема остаётся тёмной, меняется только цвет кнопок, переключателей и отметок.",
            swatches,
        ))
}

fn app_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.settings_page;
    let known = state.autostart.is_some() && !state.autostart_job.busy();
    let can = shell.elevated && known && !shell.preview;
    theme::card()
        .child(theme::header("Программа", None, None))
        .child(theme::setting_row(
            "Запускать при входе в Windows",
            if shell.elevated {
                "Программа стартует свёрнутой в трей и сразу включает обход последней стратегией."
            } else {
                "Для автозапуска нужны права администратора."
            },
            toggle(
                "set-autostart",
                state.autostart.unwrap_or(false),
                cx,
                move |shell, on, _| {
                    if !can {
                        return;
                    }
                    shell.settings_page.autostart = Some(on);
                    shell.settings_page.autostart_job.run_blocking(&shell.bg, move || {
                        crate::platform::autostart::set_autostart(on)
                    });
                },
            ),
        ))
        .child(theme::setting_row(
            "Выход",
            "Закрытие окна только прячет его в трей. Выход останавливает обход, мост и службу.",
            theme::danger_button("Выйти из программы")
                .id("set-quit")
                .on_click(cx.listener(|shell, _, _, _| {
                    instance::request_quit(shell.core.clone(), &shell.bg.handle);
                })),
        ))
}

/// Updates from GitHub releases: check, see what is new, install.
fn updates_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    use crate::backend::UpdateStage;

    let view = shell.core.update_view();
    let idle = view.stage == UpdateStage::Idle;
    let check = match view.stage {
        UpdateStage::Checking => busy("Проверяем GitHub…").into_any_element(),
        _ if !idle || shell.preview => theme::disabled_button("Проверить").into_any_element(),
        _ => theme::button("Проверить")
            .id("set-update-check")
            .on_click(cx.listener(|shell, _, _, _| {
                let core = shell.core.clone();
                shell.bg.handle.spawn(async move { core.check_updates(true).await });
            }))
            .into_any_element(),
    };

    let mut card = theme::card()
        .child(theme::header(
            "Обновления",
            Some("Новые версии берутся из релизов GitHub. Архив проверяется по SHA256, папка программы заменяется целиком, ваши списки и настройки сохраняются.".into()),
            None,
        ))
        .child(theme::setting_row(
            "Проверять автоматически",
            "При запуске и раз в 6 часов. Устанавливается только по вашей команде.",
            toggle(
                "set-auto-update",
                shell.settings.auto_update_enabled,
                cx,
                |shell, on, _| shell.update_settings(|s| s.auto_update_enabled = on),
            ),
        ))
        .child(theme::setting_row(
            format!("Установлена версия {}", env!("CARGO_PKG_VERSION")),
            match &view.info {
                Some(info) if !info.update_available => "Это последняя версия.".to_owned(),
                Some(info) => format!("Доступна версия {}.", info.latest_version),
                None => "Проверка ещё не выполнялась.".to_owned(),
            },
            check,
        ));

    match view.stage {
        UpdateStage::Downloading(percent) => {
            card = card
                .child(busy(format!("Загрузка обновления… {percent}%")))
                .child(gpui_kit::component::progress::Progress::new("update-progress").value(f32::from(percent)));
        }
        UpdateStage::Installing => {
            card = card.child(busy(
                "Устанавливаем: обход остановится, программа перезапустится сама…",
            ));
        }
        _ => {}
    }
    if let Some(error) = &view.error {
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(color(theme::BAD))
                .child(error.clone()),
        );
    }
    if let Some(info) = view.info.as_ref().filter(|info| info.update_available) {
        let mut notes = info.release_notes.trim().to_owned();
        if notes.chars().count() > 900 {
            notes = notes.chars().take(900).collect::<String>() + "…";
        }
        let url = info.release_url.clone();
        let install = if idle && shell.elevated && !shell.preview {
            theme::primary_button(format!("Обновить до {}", info.latest_version))
                .id("set-update-install")
                .on_click(cx.listener(|shell, _, _, _| {
                    let core = shell.core.clone();
                    shell.bg.handle.spawn(async move { core.install_update().await });
                }))
                .into_any_element()
        } else {
            theme::disabled_button(format!("Обновить до {}", info.latest_version)).into_any_element()
        };
        let mut tile = theme::tile().child(theme::title(
            format!("Что нового в {}", info.latest_version),
            14.0,
        ));
        if notes.is_empty() {
            tile = tile.child(theme::faint("Описание релиза пустое."));
        } else {
            for line in notes.lines().filter(|line| !line.trim().is_empty()) {
                tile = tile.child(theme::muted(line.trim().to_owned()));
            }
        }
        card = card
            .child(tile)
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(color(theme::WARN))
                    .child("На время установки обход выключится, соединения прервутся."),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(install)
                    .child(
                        theme::link("Открыть на GitHub")
                            .id("set-update-open")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            );
        if !shell.elevated {
            card = card.child(theme::faint("Для установки нужны права администратора."));
        }
    }
    card
}

/// IP-list mode and the game filter: the two switches Flowseal keeps in
/// service.bat. Both change what a strategy is applied to, not how.
fn filters_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    use crate::engine::supervisor::IpsetMode;
    use crate::platform::settings::SplitTunnelMode;

    /// Port spec that matches nothing useful: how Flowseal switches one
    /// half of the game filter off.
    const OFF_PORT: &str = "12";
    const GAME_PORTS: &str = "1024-65535";

    let s = &shell.settings;
    let mut ipset = theme::segments();
    for (index, (mode, label)) in [
        (IpsetMode::None, "Выключен"),
        (IpsetMode::Loaded, "По списку"),
        (IpsetMode::Any, "Любой IP"),
    ]
    .into_iter()
    .enumerate()
    {
        ipset = ipset.child(
            theme::segment(label, s.ipset_mode == mode)
                .id(("set-ipset", index))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.update_settings(|s| s.ipset_mode = mode);
                    restart_for_setting(shell);
                    cx.notify();
                })),
        );
    }
    let ipset_hint = match s.ipset_mode {
        IpsetMode::None => "Сейчас: обход только для сайтов из списков доменов. Адреса из IP-списка не трогаются (так у Flowseal по умолчанию).",
        IpsetMode::Loaded => "Сейчас: кроме сайтов из списков доменов, обход применяется к адресам из IP-списка (ipset-all.txt: Cloudflare и другие хостинги).",
        IpsetMode::Any => "Сейчас: обход применяется ко всем адресам на портах стратегии. Открывает больше всего, но может мешать сайтам и играм, которым обход не нужен.",
    };

    // 0 = off, 1 = TCP and UDP, 2 = TCP only, 3 = UDP only.
    let game = if s.split_tunnel_mode != SplitTunnelMode::GameMode {
        0
    } else if s.game_filter_udp == OFF_PORT {
        2
    } else if s.game_filter_tcp == OFF_PORT {
        3
    } else {
        1
    };
    let mut games = theme::segments();
    for (index, label) in ["Выключен", "TCP и UDP", "Только TCP", "Только UDP"].into_iter().enumerate() {
        games = games.child(
            theme::segment(label, game == index)
                .id(("set-game", index))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.update_settings(|s| {
                        if index == 0 {
                            if s.split_tunnel_mode == SplitTunnelMode::GameMode {
                                s.split_tunnel_mode = SplitTunnelMode::Full;
                            }
                            return;
                        }
                        s.split_tunnel_mode = SplitTunnelMode::GameMode;
                        s.game_filter_tcp = if index == 3 { OFF_PORT } else { GAME_PORTS }.to_owned();
                        s.game_filter_udp = if index == 2 { OFF_PORT } else { GAME_PORTS }.to_owned();
                    });
                    restart_for_setting(shell);
                    cx.notify();
                })),
        );
    }

    theme::card()
        .child(theme::header(
            "К чему применяется обход",
            Some("Два переключателя из service.bat Flowseal. Действуют на стратегии Flowseal и на свои конфиги с ipset-all.txt.".into()),
            None,
        ))
        .child(theme::setting_row("IP-список", ipset_hint, ipset))
        .child(theme::setting_row(
            "Игровой фильтр",
            "Добавляет в обход игровые порты 1024–65535 для адресов из IP-списка: нужен, если игра не подключается к серверам. С IP-списком «Выключен» ничего не делает.",
            games,
        ))
}
