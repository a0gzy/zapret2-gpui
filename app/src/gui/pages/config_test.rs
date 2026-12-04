//! Config test: Flowseal-style test of chosen strategies against sets of
//! addresses, and the editable address sets themselves (ByeByeDPI-style
//! lists that can also go into the user hostlist).

use std::collections::BTreeSet;

use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::component::progress::Progress;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, FontWeight, SharedString, Window};

use super::{field, new_input, set_text, text_of, toggle};
use crate::config_test::{
    self, Check, ConfigResult, DpiStatus, TargetList, TestKind, TestRequest, TestState,
};
use crate::shell::Shell;
use crate::theme::{self, color};

pub struct State {
    kind: TestKind,
    selected: BTreeSet<String>,
    seeded: bool,
    baseline: bool,
    body: bool,
    lists: Option<Vec<TargetList>>,
    /// Index of the set open in the editor.
    editing: Option<usize>,
    editor: Entity<TextareaState>,
    editor_name: Entity<InputState>,
    new_name: Entity<InputState>,
    /// Result whose details are open.
    open: Option<String>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            kind: TestKind::Standard,
            selected: BTreeSet::new(),
            seeded: false,
            baseline: true,
            body: true,
            lists: None,
            editing: None,
            editor: cx.new(|cx| TextareaState::new(window, cx).placeholder("один адрес на строку: example.com, https://site/path, PING:1.1.1.1")),
            editor_name: new_input("название набора", window, cx),
            new_name: new_input("например: Мои игры", window, cx),
            open: None,
        }
    }
}

fn lists(shell: &mut Shell) -> &mut Vec<TargetList> {
    shell.config_test.lists.get_or_insert_with(config_test::load_lists)
}

fn save(shell: &mut Shell) {
    let snapshot = lists(shell).clone();
    if let Err(e) = config_test::save_lists(&snapshot) {
        shell.err(format!("Не удалось сохранить наборы: {e}"));
    }
}

pub fn render(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = shell.core.config_test_state();
    if !shell.config_test.seeded {
        // First visit: the Flowseal collection is what this test is for.
        shell.config_test.selected = shell
            .strategies
            .iter()
            .filter(|s| s.category == "flowseal2")
            .map(|s| s.id.clone())
            .collect();
        shell.config_test.seeded = true;
    }
    let mut page = div().flex().flex_col().gap_4();
    if !shell.elevated {
        page = page.child(theme::banner(
            "Нужны права администратора",
            "Тест запускает движок обхода, а ему нужны права администратора.",
            theme::WARN,
        ));
    }
    if state.running {
        page = page.child(progress_card(&state, cx));
    } else {
        page = page.child(setup_card(shell, cx));
        page = page.child(strategies_card(shell, cx));
        if shell.config_test.kind != TestKind::Dpi {
            page = page.child(lists_card(shell, window, cx));
        }
    }
    if let Some(error) = &state.error {
        page = page.child(theme::banner("Тест не запустился", error.clone(), theme::BAD));
    }
    if !state.results.is_empty() {
        page = page.child(results_card(shell, &state, cx));
    }
    if !state.log.is_empty() {
        page = page.child(log_card(&state));
    }
    page
}

fn setup_card(shell: &mut Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let kind = shell.config_test.kind;
    let mut kinds = theme::segments();
    for (k, label) in [
        (TestKind::Standard, "Стандартный: HTTP, TLS, пинг"),
        (TestKind::Dpi, "DPI-чекер TCP 16-20"),
        (TestKind::Domains, "Домены, как в ByeByeDPI"),
    ] {
        kinds = kinds.child(
            theme::segment(label, k == kind)
                .id(SharedString::from(format!("ct-kind-{k:?}")))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.config_test.kind = k;
                    cx.notify();
                })),
        );
    }
    let hint = match kind {
        TestKind::Standard => "Как «Run Tests → Standard» у Flowseal: каждая стратегия по очереди, на каждом адресе запросы HTTP/1.1, только TLS 1.2 и только TLS 1.3 (годится любой ответ сервера) и TCP-пинг. Плюс проверка из ByeByeDPI: страница скачивается целиком, обрыв на середине — провал.",
        TestKind::Dpi => "Как «DPI checkers» у Flowseal: хосты из набора hyperion-cs/dpi-checkers на зарубежных хостингах. Короткий запрос проходит, а отправка 64 КБ зависает — значит, цензор режет соединение после 16–20 КБ. Чем меньше таких признаков, тем лучше стратегия.",
        TestKind::Domains => "Как проверка сайтов в ByeByeDPI: каждая стратегия по очереди, каждый домен из выбранных наборов открывается одним запросом, и страница должна скачаться целиком, до заявленного размера (до 1 МБ). Итог — сколько доменов открылось. Наборы YouTube, видеосерверы, Discord, Telegram, соцсети, Cloudflare — те же, что в ByeByeDPI.",
    };
    let count = shell.config_test.selected.len();
    let start = if count == 0 {
        theme::disabled_button("Выберите стратегии").into_any_element()
    } else {
        theme::primary_button(format!("Запустить тест ({count})"))
            .id("ct-start")
            .on_click(cx.listener(|shell, _, _, cx| {
                // Keep the panel order (as in the list), not the set order.
                let order: Vec<String> = shell
                    .strategies
                    .iter()
                    .filter(|s| shell.config_test.selected.contains(&s.id))
                    .map(|s| s.id.clone())
                    .collect();
                let request = TestRequest {
                    kind: shell.config_test.kind,
                    strategies: order,
                    baseline: shell.config_test.baseline,
                    body_check: shell.config_test.body,
                };
                if !shell.preview {
                    shell.core.start_config_test(&shell.bg.handle, request);
                }
                shell.config_test.open = None;
                cx.notify();
            }))
            .into_any_element()
    };
    let mut card = theme::card()
        .flex()
        .flex_col()
        .gap_3()
        .child(theme::header("Как проверяем", Some(hint.into()), Some(start)))
        .child(kinds)
        .child(theme::setting_row(
            "Сначала без обхода",
            "Первый замер с выключенным движком: видно, что заблокировано на самом деле.",
            toggle("ct-baseline", shell.config_test.baseline, cx, |shell, on, _| shell.config_test.baseline = on),
        ));
    if kind == TestKind::Standard {
        card = card.child(theme::setting_row(
            "Скачивать страницу целиком",
            "Проверка ByeByeDPI: тело ответа читается до заявленного размера (до 1 МБ). Ловит обрыв посередине, но дольше.",
            toggle("ct-body", shell.config_test.body, cx, |shell, on, _| shell.config_test.body = on),
        ));
    }
    card.child(theme::faint(
        "Соединения во время теста прерываются; в конце возвращается исходное состояние обхода. Отчёт сохраняется в configs\\test-results.",
    ))
}

fn strategies_card(shell: &mut Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let families: [(&str, fn(&crate::platform::process::LuaStrategy) -> bool); 3] = [
        ("Flowseal", |s| s.category == "flowseal2"),
        ("zapret2", |s| s.category != "flowseal2" && s.category != "flowseal" && s.category != "custom"),
        ("Свои", |s| s.category == "custom"),
    ];
    let mut quick = div().flex().flex_wrap().gap_2();
    for (i, (label, belongs)) in families.iter().enumerate() {
        let belongs = *belongs;
        quick = quick.child(
            theme::button(format!("+ {label}"))
                .id(SharedString::from(format!("ct-add-{i}")))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    let ids: Vec<String> = shell.strategies.iter().filter(|s| belongs(s)).map(|s| s.id.clone()).collect();
                    shell.config_test.selected.extend(ids);
                    cx.notify();
                })),
        );
    }
    quick = quick.child(
        theme::button("Снять всё")
            .id("ct-clear")
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.config_test.selected.clear();
                cx.notify();
            })),
    );
    let mut card = theme::card()
        .flex()
        .flex_col()
        .gap_3()
        .child(theme::header(
            "Стратегии",
            Some(format!("Выбрано: {}. Нажмите на стратегию, чтобы добавить или убрать её.", shell.config_test.selected.len()).into()),
            None,
        ))
        .child(quick);
    let mut sections = div().flex().flex_col().gap_3();
    for (label, belongs) in families {
        let members: Vec<(String, String)> = shell
            .strategies
            .iter()
            .filter(|s| belongs(s) && s.category != "flowseal")
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        if members.is_empty() {
            continue;
        }
        let mut chips = div().flex().flex_wrap().gap_2();
        for (id, name) in members {
            let on = shell.config_test.selected.contains(&id);
            let short = name.strip_prefix("Flowseal ").unwrap_or(&name).to_owned();
            chips = chips.child(
                theme::segment(short, on)
                    .id(SharedString::from(format!("ct-s-{id}")))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if !shell.config_test.selected.remove(&id) {
                            shell.config_test.selected.insert(id.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        sections = sections.child(theme::caps(label)).child(chips);
    }
    card.child(theme::scroll_box("ct-strategies", 330.0).child(sections))
}

fn lists_card(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    let all = lists(shell).clone();
    let active: usize = config_test::active_targets(&all).len();
    let mut card = theme::card().flex().flex_col().gap_3().child(theme::header(
        "Наборы адресов",
        Some(
            format!(
                "Что проверять: включено адресов — {active}. Наборы YouTube, Discord, Telegram и др. взяты из проверки сайтов ByeByeDPI, «основные» — из targets.txt Flowseal. Свои наборы можно составить и отправить в свой список доменов для обхода."
            )
            .into(),
        ),
        None,
    ));
    for (index, list) in all.iter().enumerate() {
        if list.deleted {
            continue;
        }
        if shell.config_test.editing == Some(index) {
            card = card.child(editor(shell, index, cx));
            continue;
        }
        let id_on = SharedString::from(format!("ct-l-on-{index}"));
        let mut row = div()
            .flex()
            .items_center()
            .gap_3()
            .child(toggle(id_on, list.active, cx, move |shell, on, _| {
                if let Some(l) = lists(shell).get_mut(index) {
                    l.active = on;
                }
                save(shell);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(list.name.clone()))
                    .child(theme::faint(format!(
                        "{} адресов{}",
                        list.items.len(),
                        if list.builtin && list.modified { " · изменён" } else if list.builtin { " · встроенный" } else { "" }
                    ))),
            )
            .child(
                theme::button("Изменить")
                    .id(SharedString::from(format!("ct-l-edit-{index}")))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        let Some(l) = lists(shell).get(index).cloned() else { return };
                        set_text(&shell.config_test.editor_name, l.name.clone(), window, cx);
                        let text = l.items.join("\n");
                        shell.config_test.editor.update(cx, |state, cx| state.set_value(text, window, cx));
                        shell.config_test.editing = Some(index);
                        cx.notify();
                    })),
            )
            .child(
                theme::button("В мой список")
                    .id(SharedString::from(format!("ct-l-host-{index}")))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        let Some(l) = lists(shell).get(index).cloned() else { return };
                        let (added, skipped) = config_test::add_to_user_hostlist(&l);
                        shell.ok(format!(
                            "В list-general-user.txt добавлено доменов: {added}{}",
                            if skipped > 0 { format!(", пропущено (уже есть или не домен): {skipped}") } else { String::new() }
                        ));
                        cx.notify();
                    })),
            );
        if !list.builtin || list.modified {
            let builtin = list.builtin;
            row = row.child(
                theme::danger_button(if builtin { "Сбросить" } else { "Удалить" })
                    .id(SharedString::from(format!("ct-l-del-{index}")))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        let all = lists(shell);
                        if builtin {
                            if let Some(l) = all.get_mut(index) {
                                l.modified = false;
                            }
                        } else if index < all.len() {
                            all.remove(index);
                        }
                        save(shell);
                        // Built-ins come back from the program copy.
                        shell.config_test.lists = Some(config_test::load_lists());
                        cx.notify();
                    })),
            );
        }
        card = card.child(row);
    }
    let _ = window;
    card.child(theme::divider()).child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(theme::muted("Новый набор").flex_1())
            .child(field(&shell.config_test.new_name, 220.0))
            .child(
                theme::button("Создать")
                    .id("ct-l-new")
                    .on_click(cx.listener(|shell, _, window, cx| {
                        let name = text_of(&shell.config_test.new_name, cx);
                        if name.is_empty() {
                            shell.err("Введите название набора");
                            return;
                        }
                        let id = format!(
                            "user-{}",
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis())
                                .unwrap_or(0)
                        );
                        let all = lists(shell);
                        all.push(TargetList {
                            id,
                            name: name.clone(),
                            items: Vec::new(),
                            active: true,
                            builtin: false,
                            modified: false,
                            deleted: false,
                        });
                        let index = all.len() - 1;
                        save(shell);
                        set_text(&shell.config_test.new_name, "", window, cx);
                        set_text(&shell.config_test.editor_name, name, window, cx);
                        shell.config_test.editor.update(cx, |state, cx| state.set_value("", window, cx));
                        shell.config_test.editing = Some(index);
                        cx.notify();
                    })),
            ),
    )
}

fn editor(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded(px(10.0))
        .bg(color(theme::SURFACE))
        .border_1()
        .border_color(theme::tint(theme::accent(), 0.5))
        .child(field(&shell.config_test.editor_name, 320.0))
        .child(Textarea::new(&shell.config_test.editor).h(px(180.0)))
        .child(theme::faint("Строки вида example.com, https://site/path, PING:1.1.1.1 или Name = \"https://site\" (как в targets.txt Flowseal). Можно через пробел."))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    theme::primary_button("Сохранить")
                        .id("ct-ed-save")
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            let name = text_of(&shell.config_test.editor_name, cx);
                            let text = shell.config_test.editor.read(cx).value().to_string();
                            let items = config_test::parse_items(&text);
                            let bad: Vec<String> = items.iter().filter(|i| config_test::parse_target(i).is_none()).cloned().collect();
                            if !bad.is_empty() {
                                shell.err(format!("Не похоже на адрес: {}", bad.into_iter().take(3).collect::<Vec<_>>().join(", ")));
                                return;
                            }
                            if let Some(l) = lists(shell).get_mut(index) {
                                if !name.is_empty() {
                                    l.name = name;
                                }
                                l.items = items;
                                if l.builtin {
                                    l.modified = true;
                                }
                            }
                            save(shell);
                            shell.config_test.editing = None;
                            cx.notify();
                        })),
                )
                .child(
                    theme::button("Отмена")
                        .id("ct-ed-cancel")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.config_test.editing = None;
                            cx.notify();
                        })),
                ),
        )
}

fn progress_card(state: &TestState, cx: &mut Context<Shell>) -> impl IntoElement {
    let percent = if state.total == 0 { 0.0 } else { (state.index.saturating_sub(1)) as f32 / state.total as f32 * 100.0 };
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
                        .child(theme::caps(match state.kind {
                            TestKind::Standard => "ТЕСТ КОНФИГОВ · СТАНДАРТНЫЙ",
                            TestKind::Dpi => "ТЕСТ КОНФИГОВ · DPI TCP 16-20",
                            TestKind::Domains => "ТЕСТ КОНФИГОВ · ДОМЕНЫ (BYEBYEDPI)",
                        }))
                        .child(theme::title(format!("{} из {}: {}", state.index, state.total, state.current), 18.0)),
                )
                .child(
                    theme::button("Остановить")
                        .id("ct-cancel")
                        .on_click(cx.listener(|shell, _, _, _| shell.core.cancel_config_test())),
                ),
        )
        .child(Progress::new("ct-progress").value(percent))
        .child(theme::faint(format!("Адресов в замере: {} · прошло {} с", state.targets, state.elapsed())))
}

fn check_color(c: Check) -> u32 {
    match c {
        Check::Ok => theme::GOOD,
        Check::Unsup | Check::Skipped => theme::TEXT_3,
        Check::Ssl | Check::Dns => theme::WARN,
        Check::Fail => theme::BAD,
    }
}

fn score_color(r: &ConfigResult) -> u32 {
    if r.error.is_some() {
        theme::BAD
    } else if r.percent() >= 90 {
        theme::GOOD
    } else if r.percent() >= 60 {
        theme::WARN
    } else {
        theme::BAD
    }
}

fn results_card(shell: &mut Shell, state: &TestState, cx: &mut Context<Shell>) -> impl IntoElement {
    let ranked = state.ranked();
    let best = state.best();
    let mut actions = div().flex().gap_2();
    if let (Some(best), false) = (&best, state.running) {
        let id = best.id.clone();
        actions = actions.child(
            theme::primary_button(format!("Включить «{}»", best.name))
                .id("ct-apply")
                .on_click(cx.listener(move |shell, _, _, _| {
                    let core = shell.core.clone();
                    let id = id.clone();
                    shell.bg.run(async move { core.start(Some(id)).await });
                })),
        );
    }
    if let Some(path) = &state.report {
        let path = path.clone();
        actions = actions.child(
            theme::button("Открыть отчёт")
                .id("ct-report")
                .on_click(cx.listener(move |shell, _, _, _| {
                    if let Err(error) = crate::platform::open_in_shell(&path) {
                        shell.err(error);
                    }
                })),
        );
    }
    let mut card = theme::card().flex().flex_col().gap_2().child(theme::header(
        if state.running { "Результаты (идёт тест)" } else { "Результаты" },
        Some("Сверху лучшие: больше успешных проверок, меньше признаков обрыва, ниже пинг. Нажмите на строку, чтобы увидеть адреса.".into()),
        Some(actions.into_any_element()),
    ));
    let mut list = div().flex().flex_col().gap_2();
    for r in ranked {
        let key = format!("{}#{}", r.id, r.baseline);
        let open = shell.config_test.open.as_deref() == Some(key.as_str());
        let hex = score_color(&r);
        let summary = match &r.error {
            Some(e) => e.clone(),
            None => {
                let mut s = format!("{}/{} · {}%", r.ok, r.total, r.percent());
                if let Some(ms) = r.avg_ping_ms {
                    s.push_str(&format!(" · пинг {ms} мс"));
                }
                if r.blocked_hint > 0 {
                    s.push_str(&format!(" · обрыв 16-20 КБ: {}", r.blocked_hint));
                }
                s
            }
        };
        let k2 = key.clone();
        let mut row = div()
            .id(SharedString::from(format!("ct-r-{key}")))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded(px(8.0))
            .bg(color(theme::SURFACE))
            .cursor_pointer()
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.config_test.open = if shell.config_test.open.as_deref() == Some(k2.as_str()) { None } else { Some(k2.clone()) };
                cx.notify();
            }))
            .child(theme::dot(hex))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.0))
                    .font_weight(if best.as_ref().is_some_and(|b| b.id == r.id && !r.baseline) { FontWeight::BOLD } else { FontWeight::MEDIUM })
                    .child(r.name.clone()),
            )
            .child(div().text_size(px(13.0)).text_color(color(hex)).child(summary));
        if r.baseline {
            row = row.border_1().border_color(color(theme::BORDER));
        }
        list = list.child(row);
        if open {
            list = list.child(details(&r));
        }
    }
    card.child(theme::scroll_box("ct-results", 520.0).child(list))
}

fn token(label: &str, c: Check) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(92.0))
        .text_size(px(12.0))
        .text_color(color(check_color(c)))
        .child(format!("{label}:{}", c.word()))
}

fn details(r: &ConfigResult) -> impl IntoElement {
    let mut block = div().flex().flex_col().gap(px(2.0)).pl_6().pb_2();
    for t in &r.targets {
        let mut line = div().flex().items_center().gap_2().child(
            div()
                .w(px(240.0))
                .flex_none()
                .overflow_hidden()
                .text_size(px(12.5))
                .text_color(color(theme::TEXT_2))
                .child(t.name.clone()),
        );
        if t.page_only {
            block = block.child(line.child(token("Страница", t.body)));
            continue;
        }
        if !t.ping_only {
            line = line
                .child(token("HTTP", t.http))
                .child(token("TLS1.2", t.tls12))
                .child(token("TLS1.3", t.tls13))
                .child(token("Тело", t.body));
        }
        line = line.child(
            div()
                .text_size(px(12.0))
                .text_color(color(if t.ping_ms.is_some() { theme::TEXT_2 } else { theme::BAD }))
                .child(t.ping_ms.map_or("пинг: нет".to_owned(), |ms| format!("пинг {ms} мс"))),
        );
        block = block.child(line);
    }
    for d in &r.dpi {
        let mut line = div().flex().items_center().gap_2().child(
            div()
                .w(px(300.0))
                .flex_none()
                .overflow_hidden()
                .text_size(px(12.5))
                .text_color(color(theme::TEXT_2))
                .child(format!("{} {} · {}", d.country, d.provider, d.host)),
        );
        for (label, s) in &d.lines {
            let (word, hex) = match s {
                DpiStatus::Ok => ("OK", theme::GOOD),
                DpiStatus::LikelyBlocked => ("ОБРЫВ", theme::WARN),
                DpiStatus::Fail => ("ERR", theme::BAD),
            };
            line = line.child(
                div()
                    .w(px(110.0))
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(color(hex))
                    .child(format!("{label}:{word}")),
            );
        }
        block = block.child(line);
    }
    block
}

fn log_card(state: &TestState) -> impl IntoElement {
    const SHOWN: usize = 12;
    let mut card = theme::card().gap_1().child(theme::title("Ход теста", 16.0));
    let skip = state.log.len().saturating_sub(SHOWN);
    for line in state.log.iter().skip(skip) {
        card = card.child(
            div()
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(color(theme::TEXT_2))
                .child(line.clone()),
        );
    }
    card
}
