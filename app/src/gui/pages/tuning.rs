//! Tuning: pick the best installed strategy, or build a new config from
//! the blockcheck2 grid. Settings first, the run is started from here.

use std::sync::atomic::Ordering;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, FontWeight, Window};

use super::{busy, field, new_input, set_text, status_color, status_text, text_of, toggle};
use crate::backend::{Snapshot, TuneKind, TunePhase, TuneState};
use crate::engine::probes::{ProbeStatus, StrategyProbeResult};
use crate::platform::process::LuaStrategy;
use crate::platform::settings::AppSettings;
use crate::shell::{Page, Shell};
use crate::strategy_grid::History;
use crate::theme::{self, color};
use crate::tuning::LogLevel;

pub struct State {
    custom: Entity<InputState>,
    /// Ids of generated configs already saved as profiles in this run.
    saved: Vec<String>,
    /// How many grid chains the generator history holds; None = recount.
    tried: Option<usize>,
}

impl State {
    pub fn new(settings: &AppSettings, window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let custom = new_input("например rutracker.org", window, cx);
        set_text(&custom, settings.autotune_custom_target.clone(), window, cx);
        // The site is stored when the field is left or Enter is pressed.
        cx.subscribe(&custom, |shell: &mut Shell, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let value = text_of(&input, cx);
                if value != shell.settings.autotune_custom_target {
                    shell.update_settings(|s| s.autotune_custom_target = value);
                }
            }
        })
        .detach();
        Self {
            custom,
            saved: Vec::new(),
            tried: None,
        }
    }
}

pub fn render(
    shell: &mut Shell,
    snap: &Snapshot,
    _window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let tune = shell.core.tune_state();
    if tune.running {
        // The run adds to the history; count again when it ends.
        shell.tuning.tried = None;
        if tune.index <= 1 && tune.results.is_empty() {
            shell.tuning.saved.clear();
        }
    }
    let mut page = div().flex().flex_col().gap_4();
    if !shell.elevated {
        page = page.child(theme::banner(
            "Нужны права администратора",
            "Подбор запускает движок обхода, а ему нужны права администратора.",
            theme::WARN,
        ));
    }
    page = page.child(common_card(shell, &tune, cx));
    if tune.running {
        page = page.child(progress_card(shell, &tune, cx));
    } else {
        page = page.child(
            div()
                .flex()
                .gap_4()
                .child(pick_card(shell, cx))
                .child(generate_card(shell, cx)),
        );
    }
    if !tune.running && (tune.error.is_some() || !tune.results.is_empty() || !tune.log.is_empty()) {
        page = page.child(summary_card(shell, snap, &tune, cx));
    }
    if !tune.results.is_empty() {
        page = page.child(results_card(shell, &tune, cx));
    }
    if !tune.log.is_empty() {
        page = page.child(log_card(&tune));
    }
    page
}

/// Settings both kinds of run share: the extra site every check must
/// open, and whether the quick screen is skipped.
fn common_card(shell: &Shell, tune: &TuneState, cx: &mut Context<Shell>) -> impl IntoElement {
    let deep = shell.core.tune_deep.load(Ordering::SeqCst);
    let mut card = theme::card().child(theme::header(
        "Как это работает",
        Some(
            "Движок по очереди запускается на каждом варианте и проверяет YouTube, Discord и голос. Соединения во время проверки прерываются; в конце возвращается исходное состояние обхода."
                .into(),
        ),
        None,
    ));
    card = card.child(theme::setting_row(
        "Свой сайт для проверки",
        "Необязательно. Если указан, вариант должен открывать и его. Адрес без https://.",
        field(&shell.tuning.custom, 260.0),
    ));
    card = card.child(theme::setting_row(
        "Точная проверка каждого варианта",
        "Без быстрого отсева: каждый вариант сразу проходит полную проверку в два замера, YouTube — с загрузкой страницы. В два-три раза дольше, но надёжнее.",
        toggle("tune-deep", deep, cx, |shell, on, _| {
            shell.core.tune_deep.store(on, Ordering::SeqCst);
        }),
    ));
    if tune.running {
        card = card.child(theme::faint(
            "Изменения настроек применятся к следующему запуску подбора.",
        ));
    }
    card
}

fn start_button(shell: &Shell, label: &'static str, id: &'static str) -> Result<gpui_kit::Stateful<gpui_kit::Div>, gpui_kit::Div> {
    let blocked = shell.preview || !shell.elevated || shell.core.probe_cycle_running();
    if blocked {
        Err(theme::disabled_button(label))
    } else {
        Ok(theme::primary_button(label).id(id))
    }
}

fn pick_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let core = shell.core.clone();
    let include_z1 = shell.settings.autotune_include_zapret1;
    let fast = core.tune_fast.load(Ordering::SeqCst);
    let deep = core.tune_deep.load(Ordering::SeqCst);
    let installed = crate::tuning::candidates().len();

    let button = match start_button(shell, "Подобрать лучшую", "tune-pick") {
        Ok(button) => button
            .on_click(cx.listener(|shell, _, _, _| {
                shell.core.start_autotune(&shell.bg.handle);
            }))
            .into_any_element(),
        Err(disabled) => disabled.into_any_element(),
    };

    theme::card()
        .flex_1()
        .min_w_0()
        .child(theme::caps("ИЗ ГОТОВЫХ СТРАТЕГИЙ"))
        .child(theme::title("Подобрать лучшую", 18.0))
        .child(theme::muted(if deep {
            format!("Проверит {installed} установленных стратегий, каждую точно: YouTube с загрузкой страницы, Discord, два замера.")
        } else {
            format!("Проверит {installed} установленных стратегий: быстро все, потом точно до восьми лучших.")
        }))
        .child(theme::divider())
        .child(theme::setting_row(
            "Стратегии zapret1 (Flowseal)",
            "Добавить в проверку пресеты на движке winws. Идут после всех zapret2.",
            toggle("tune-z1", include_z1, cx, |shell, on, _| {
                shell.update_settings(|s| s.autotune_include_zapret1 = on);
            }),
        ))
        .child(theme::setting_row(
            "Остановиться на идеальном результате",
            "Не проверять остальных финалистов, когда один прошёл все проверки.",
            toggle("tune-fast", fast, cx, |shell, on, _| {
                shell.core.tune_fast.store(on, Ordering::SeqCst);
            }),
        ))
        .child(div().flex().pt_1().child(button))
}

fn generate_card(shell: &mut Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let core = shell.core.clone();
    let limit = core.gen_limit.load(Ordering::SeqCst);
    let skip = core.gen_skip_tried.load(Ordering::SeqCst);
    let deep = core.tune_deep.load(Ordering::SeqCst);
    let keys = crate::strategy_mix::all_keys();
    let total = keys.len();
    let tried = *shell.tuning.tried.get_or_insert_with(|| {
        let history = History::load();
        keys.iter().filter(|key| history.tried.contains_key(*key)).count()
    });

    let mut limits = theme::segments();
    for (value, label) in [(30usize, "30"), (60, "60"), (100, "100"), (500, "все")] {
        limits = limits.child(
            theme::segment(label, limit == value)
                .id(("gen-limit", value))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.core.gen_limit.store(value, Ordering::SeqCst);
                    cx.notify();
                })),
        );
    }

    let button = match start_button(shell, "Создать конфиг", "tune-generate") {
        Ok(button) => button
            .on_click(cx.listener(|shell, _, _, _| {
                shell.core.start_generator(&shell.bg.handle);
            }))
            .into_any_element(),
        Err(disabled) => disabled.into_any_element(),
    };

    let mut history_line = div()
        .flex()
        .items_center()
        .gap_3()
        .child(theme::faint(format!("Испробовано {tried} из {total} цепочек.")));
    if tried > 0 {
        history_line = history_line.child(
            theme::link("Забыть историю")
                .id("gen-forget")
                .on_click(cx.listener(|shell, _, _, cx| {
                    match History::clear() {
                        Ok(()) => {
                            shell.tuning.tried = None;
                            shell.ok("История проверенных вариантов очищена");
                        }
                        Err(error) => shell.err(format!("Не удалось очистить историю: {error}")),
                    }
                    cx.notify();
                })),
        );
    }

    theme::card()
        .flex_1()
        .min_w_0()
        .child(theme::caps("НОВЫЙ КОНФИГ"))
        .child(theme::title("Создать свой конфиг", 18.0))
        .child(theme::muted(format!(
            "Подбирает цепочку отдельно для YouTube, остальных сайтов и Discord из блоков готовых стратегий, потом проверяет лучшие сочетания. Около {} секунд на вариант.",
            if deep { 10 } else { 5 }
        )))
        .child(theme::divider())
        .child(theme::setting_row(
            "Вариантов за прогон",
            "Чем больше, тем дольше и тем выше шанс найти рабочий.",
            limits,
        ))
        .child(theme::setting_row(
            "Пропускать уже испробованные",
            "Программа помнит проверенные цепочки, берёт новые и продолжает от лучших найденных.",
            toggle("gen-skip", skip, cx, |shell, on, _| {
                shell.core.gen_skip_tried.store(on, Ordering::SeqCst);
            }),
        ))
        .child(history_line)
        .child(div().flex().pt_1().child(button))
}

fn progress_card(shell: &Shell, tune: &TuneState, cx: &mut Context<Shell>) -> impl IntoElement {
    let generate = tune.kind == TuneKind::Generate;
    let phase = match tune.phase {
        TunePhase::Screen if generate && tune.deep => "Шаг 1 из 2 · точный подбор цепочек по группам",
        TunePhase::Screen if generate => "Шаг 1 из 2 · подбор цепочек по группам",
        TunePhase::Screen => "Шаг 1 из 2 · быстрая проверка YouTube",
        TunePhase::Final if tune.deep && !generate => "Точная проверка каждой стратегии",
        TunePhase::Final => "Шаг 2 из 2 · точная проверка лучших",
    };
    let percent = if tune.total == 0 {
        0.0
    } else {
        tune.index as f32 / tune.total as f32 * 100.0
    };
    let cancelling = shell.core.tune_cancel_requested();
    let cancel = if cancelling {
        theme::disabled_button("Останавливаем…").into_any_element()
    } else {
        theme::button("Остановить")
            .id("tune-cancel")
            .on_click(cx.listener(|shell, _, _, _| shell.core.cancel_autotune()))
            .into_any_element()
    };
    theme::hero_card(theme::accent(), 0.10)
        .child(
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
                        .child(theme::caps(if generate { "СОЗДАНИЕ КОНФИГА" } else { "ПОДБОР СТРАТЕГИИ" }))
                        .child(theme::title(phase, 18.0)),
                )
                .child(cancel),
        )
        .child(Progress::new("tune-progress").value(percent))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(busy(format!("{} из {} · {}", tune.index, tune.total, tune.current)))
                .child(theme::faint(match tune.screened.len() {
                    0 => String::new(),
                    done => {
                        let passed = tune
                            .screened
                            .iter()
                            .filter(|r| r.engine_running && r.error.is_none() && ok(r.youtube_status))
                            .count();
                        format!("быструю проверку прошли {passed} из {done}")
                    }
                })),
        )
}

fn ok(status: ProbeStatus) -> bool {
    matches!(status, ProbeStatus::Operational | ProbeStatus::Degraded)
}

fn summary_card(
    shell: &Shell,
    snap: &Snapshot,
    tune: &TuneState,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let generate = tune.kind == TuneKind::Generate;
    if let Some(error) = &tune.error {
        return theme::banner("Подбор не выполнен", error.clone(), theme::BAD).into_any_element();
    }
    let Some(winner) = tune.winner() else {
        let text = if tune.cancelled {
            "Проверка остановлена до конца. Можно запустить её снова."
        } else if generate {
            "В этом прогоне рабочего конфига не нашлось. Запустите ещё раз: с галочкой «Пропускать уже испробованные» программа возьмёт следующие варианты."
        } else {
            "Ни одна стратегия не прошла проверку. Попробуйте создать свой конфиг или включить в подбор стратегии zapret1."
        };
        return theme::banner(
            if tune.cancelled { "Остановлено" } else { "Подходящего варианта нет" },
            text,
            theme::WARN,
        )
        .into_any_element();
    };

    let max = tune.max_score();
    let mut actions = div().flex().items_center().gap_2().pt_1();
    if generate {
        if shell.tuning.saved.contains(&winner.strategy_id) {
            actions = actions.child(theme::pill("СОХРАНЁН В «СВОИ КОНФИГИ»", theme::GOOD));
        } else {
            let result = winner.clone();
            let enable = winner.clone();
            actions = actions
                .child(
                    theme::primary_button("Сохранить и включить")
                        .id("tune-save-start")
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if let Some(id) = save_generated(shell, &enable) {
                                let core = shell.core.clone();
                                shell.bg.run(async move { core.start(Some(id)).await });
                                shell.ok("Конфиг сохранён и включён");
                            }
                            cx.notify();
                        })),
                )
                .child(
                    theme::button("Только сохранить")
                        .id("tune-save")
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if save_generated(shell, &result).is_some() {
                                shell.ok("Конфиг сохранён в «Свои конфиги»");
                            }
                            cx.notify();
                        })),
                );
        }
    } else {
        let active = snap.link.running() && snap.link.active_strategy() == Some(winner.strategy_id.as_str());
        if active {
            actions = actions.child(theme::pill("УЖЕ РАБОТАЕТ", theme::GOOD));
        } else {
            let id = winner.strategy_id.clone();
            actions = actions.child(
                theme::primary_button("Включить эту стратегию")
                    .id("tune-apply")
                    .on_click(cx.listener(move |shell, _, _, _| {
                        let core = shell.core.clone();
                        let id = id.clone();
                        shell.bg.run(async move { core.start(Some(id)).await });
                    })),
            );
        }
        actions = actions.child(
            theme::button("Все стратегии")
                .id("tune-to-strategies")
                .on_click(cx.listener(|shell, _, _, cx| shell.go(Page::Strategies, cx))),
        );
    }

    theme::hero_card(theme::GOOD, 0.12)
        .child(theme::caps(if generate { "ЛУЧШИЙ КОНФИГ" } else { "ЛУЧШИЙ РЕЗУЛЬТАТ" }))
        .child(theme::title(winner.strategy_name.clone(), 20.0))
        .child(theme::muted(format!(
            "{} из {max} баллов{}",
            winner.score,
            winner
                .average_ping_ms
                .map_or_else(String::new, |ms| format!(" · средний отклик {ms} мс"))
        )))
        .child(actions)
        .into_any_element()
}

/// Saves a generated config as a custom profile; returns the profile id.
fn save_generated(shell: &mut Shell, result: &StrategyProbeResult) -> Option<String> {
    let tune = shell.core.tune_state();
    let config = tune.generated_args(&result.strategy_id)?.clone();
    let profile_id = format!("auto-{}-{}", config.id, crate::backend::now_epoch());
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
            shell.tuning.saved.push(config.id);
            shell.reload_strategies();
            Some(profile_id)
        }
        Err(error) => {
            shell.err(error);
            None
        }
    }
}

fn results_card(shell: &Shell, tune: &TuneState, cx: &mut Context<Shell>) -> impl IntoElement {
    let generate = tune.kind == TuneKind::Generate;
    let custom = tune.custom_target.is_some();
    let max = tune.max_score();
    let cell = |width: f32| div().w(px(width)).flex_none();
    let head = |text: &'static str, width: f32| cell(width).child(theme::caps(text));

    let mut header = div()
        .flex()
        .pr_3()
        .items_center()
        .gap_3()
        .px_3()
        .child(div().flex_1().min_w_0().child(theme::caps(if generate { "КОНФИГ" } else { "СТРАТЕГИЯ" })))
        .child(head("YOUTUBE", 104.0))
        .child(head("DISCORD", 104.0))
        .child(head("ГОЛОС", 92.0));
    if custom {
        header = header.child(head("СВОЙ САЙТ", 104.0));
    }
    header = header.child(head("БАЛЛЫ", 64.0));
    if generate {
        header = header.child(cell(92.0));
    }

    let mut table = theme::card()
        .gap_1()
        .child(theme::title("Результаты точной проверки", 16.0))
        .child(div().h(px(4.0)))
        .child(header);
    let mut rows = div().flex().flex_col().gap_1();
    for (row_index, r) in tune.ranked().into_iter().enumerate() {
        let status = |s: ProbeStatus, ms: Option<u64>, width: f32| {
            cell(width)
                .text_size(px(12.5))
                .text_color(color(status_color(s)))
                .child(match ms {
                    Some(ms) => format!("{} · {ms} мс", status_text(s)),
                    None => status_text(s).to_owned(),
                })
        };
        let score_color = if !r.engine_running {
            theme::BAD
        } else if r.score == max {
            theme::GOOD
        } else if r.score * 2 >= max {
            theme::WARN
        } else {
            theme::TEXT_2
        };
        let mut row = div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded(px(8.0))
            .when(row_index % 2 == 0, |row| row.bg(color(theme::RAISED)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.0))
                    .child(r.strategy_name.clone()),
            )
            .child(status(r.youtube_status, r.youtube_ms, 104.0))
            .child(status(r.discord_status, r.discord_ms, 104.0))
            .child(status(r.voice_status, None, 92.0));
        if custom {
            row = row.child(match r.custom_status {
                Some(s) => status(s, r.custom_ms, 104.0),
                None => cell(104.0),
            });
        }
        row = row.child(
            cell(64.0)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(score_color))
                .child(if r.engine_running {
                    format!("{}/{max}", r.score)
                } else {
                    "сбой".to_owned()
                }),
        );
        if generate {
            let saved = shell.tuning.saved.contains(&r.strategy_id);
            let action = if saved {
                cell(92.0).child(theme::faint("сохранён"))
            } else if r.engine_running && r.score > 0 && !tune.running {
                let result = r.clone();
                cell(92.0).child(
                    theme::link("Сохранить")
                        .id(("tune-row-save", row_index))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if save_generated(shell, &result).is_some() {
                                shell.ok("Конфиг сохранён в «Свои конфиги»");
                            }
                            cx.notify();
                        })),
                )
            } else {
                cell(92.0)
            };
            row = row.child(action);
        }
        rows = rows.child(row);
    }
    table.child(theme::scroll_box("tune-rows", 480.0).child(rows))
}

fn log_card(tune: &TuneState) -> impl IntoElement {
    const SHOWN: usize = 14;
    let mut card = theme::card().gap_1().child(theme::title("Ход проверки", 16.0)).child(div().h(px(2.0)));
    let skip = tune.log.len().saturating_sub(SHOWN);
    if skip > 0 {
        card = card.child(theme::faint(format!("… ещё {skip} строк выше")));
    }
    for line in tune.log.iter().skip(skip) {
        let hex = match line.level {
            LogLevel::Good => theme::GOOD,
            LogLevel::Bad => theme::BAD,
            LogLevel::Info => theme::TEXT_2,
        };
        card = card.child(
            div()
                .flex()
                .gap_3()
                .text_size(px(12.5))
                .line_height(px(18.0))
                .child(
                    div()
                        .w(px(46.0))
                        .flex_none()
                        .text_color(color(theme::TEXT_3))
                        .child(format!("{:02}:{:02}", line.secs / 60, line.secs % 60)),
                )
                .child(div().flex_1().min_w_0().text_color(color(hex)).child(line.text.clone())),
        );
    }
    card
}
