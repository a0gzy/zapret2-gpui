//! Address recorder: which domains and addresses a program connects to,
//! and adding the found ones to a site group.
//!
//! The recording itself runs in the service (`engine/flow_recorder.rs`);
//! this screen picks the programs, starts and stops it and shows the result.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, Window};

use super::{apps, busy, field, new_input, set_text, text_of};
use crate::engine::flow_recorder::{self, RecordedAddress, RecorderStatus, Target, MAX_APPS};
use crate::platform::app_split;
use crate::shell::{Background, Page, Shell, Slot};
use crate::site_groups::SiteGroups;
use crate::theme::{self, color};

/// How often the result is refreshed while a recording runs.
const POLL: Duration = Duration::from_secs(2);
/// Result rows drawn at once.
const SHOWN: usize = 300;

type Reply = Result<RecorderStatus, String>;

pub struct State {
    /// Programs to record: normalized paths of their executables.
    chosen: BTreeSet<String>,
    status: RecorderStatus,
    /// When `status` arrived: the timer keeps running between refreshes.
    status_at: Instant,
    poll: Slot<Reply>,
    /// Start or stop in flight.
    action: Slot<Reply>,
    last_poll: Option<Instant>,
    /// The result folded into what a group takes: domains and bare addresses.
    rows: Vec<Target>,
    /// Checkboxes the user changed; the others follow the default.
    picks: HashMap<String, bool>,
    /// Group the selection goes to; None = a new one.
    group: Option<String>,
    /// Existing groups: id and name.
    groups: Vec<(String, String)>,
    new_group: Entity<InputState>,
    path: Entity<InputState>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            chosen: BTreeSet::new(),
            status: RecorderStatus::default(),
            status_at: Instant::now(),
            poll: Slot::default(),
            action: Slot::default(),
            last_poll: None,
            rows: Vec::new(),
            picks: HashMap::new(),
            group: None,
            groups: Vec::new(),
            new_group: new_input("Название новой группы", window, cx),
            path: new_input(r"C:\Games\game.exe", window, cx),
        }
    }

    /// Called when the screen opens: the groups to offer and the state of
    /// a recording that may have been left running.
    pub fn enter(&mut self, bg: &Background) {
        self.load_groups();
        if bg.preview {
            if self.rows.is_empty() {
                self.chosen = [r"c:\games\arena\arena.exe", r"c:\games\arena\launcher.exe"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                self.set_status(sample());
                if self.groups.is_empty() {
                    self.groups = vec![("g1".to_owned(), "Игра (пример)".to_owned())];
                    self.group = Some("g1".to_owned());
                }
            }
            return;
        }
        self.request(bg);
    }

    fn load_groups(&mut self) {
        self.groups = SiteGroups::load()
            .groups
            .into_iter()
            .map(|group| (group.id, group.name))
            .collect();
        let known = self.group.as_ref().is_some_and(|id| self.groups.iter().any(|(known, _)| known == id));
        if !known {
            self.group = self.groups.first().map(|(id, _)| id.clone());
        }
    }

    fn request(&mut self, bg: &Background) {
        if self.poll.busy() {
            return;
        }
        self.last_poll = Some(Instant::now());
        let core = bg.core.clone();
        self.poll.run(bg, async move { core.recorder_status().await });
    }

    fn set_status(&mut self, status: RecorderStatus) {
        // A recording found running (the window was closed meanwhile)
        // brings its programs back.
        if status.recording && self.chosen.is_empty() {
            self.chosen = status.apps.iter().cloned().collect();
        }
        self.rows = flow_recorder::targets(&status.entries);
        self.status = status;
        self.status_at = Instant::now();
    }

    fn picked(&self, row: &Target) -> bool {
        self.picks.get(&row.value).copied().unwrap_or_else(|| default_pick(row))
    }

    fn selection(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter(|row| self.picked(row))
            .map(|row| row.value.clone())
            .collect()
    }
}

/// Checked from the start: every domain, and bare addresses that are
/// neither shared CDN ones nor UDP-only (a site group acts on TCP).
fn default_pick(row: &Target) -> bool {
    row.named || (row.tcp && row.cdn.is_none())
}

/// What the layout check shows instead of a real recording.
fn sample() -> RecorderStatus {
    let entry = |ip: &str, port: u16, proto: &str, count: u32, domain: Option<&str>, cdn: Option<&str>| RecordedAddress {
        ip: ip.to_owned(),
        port,
        proto: proto.to_owned(),
        count,
        domain: domain.map(str::to_owned),
        aliases: Vec::new(),
        apps: vec!["arena.exe".to_owned()],
        cdn: cdn.map(str::to_owned),
    };
    let mut entries = vec![
        entry("45.10.20.30", 443, "tcp", 14, Some("lobby.arena-game.com"), None),
        entry("45.10.20.31", 443, "tcp", 6, Some("lobby.arena-game.com"), None),
        entry("104.18.5.5", 443, "tcp", 9, Some("cdn.arena-game.com"), Some("Cloudflare")),
        entry("45.10.21.7", 8443, "tcp", 4, Some("auth.arena-game.com"), None),
        entry("151.101.65.140", 443, "tcp", 3, Some("static.arena-launcher.net"), Some("Fastly")),
        entry("185.40.64.12", 443, "tcp", 5, None, None),
        entry("104.16.80.1", 443, "tcp", 2, None, Some("Cloudflare")),
    ];
    entries.extend((0..6).map(|n| entry("162.249.72.5", 5000 + n, "udp", 2, None, None)));
    entries[4].apps = vec!["launcher.exe".to_owned()];
    RecorderStatus {
        recording: false,
        apps: vec![r"c:\games\arena\arena.exe".to_owned(), r"c:\games\arena\launcher.exe".to_owned()],
        elapsed_secs: 134,
        limit_secs: flow_recorder::MAX_RECORDING.as_secs(),
        flows_seen: 61,
        dns_answers: 23,
        entries,
        ..RecorderStatus::default()
    }
}

fn clock(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

/// "1 адрес", "3 адреса", "12 адресов".
fn addresses_text(n: usize) -> String {
    let word = match (n % 10, n % 100) {
        (_, 11..=14) => "адресов",
        (1, _) => "адрес",
        (2..=4, _) => "адреса",
        _ => "адресов",
    };
    format!("{n} {word}")
}

/// Checks or unchecks every row.
fn set_all(shell: &mut Shell, on: bool) {
    let state = &mut shell.collector;
    state.picks = state.rows.iter().map(|row| (row.value.clone(), on)).collect();
}

/// Adds or removes a program from the ones to record.
fn toggle_program(shell: &mut Shell, path: String) {
    let chosen = &mut shell.collector.chosen;
    if chosen.remove(&path) {
        return;
    }
    if chosen.len() >= MAX_APPS {
        shell.err(format!("За одну запись можно наблюдать не больше {MAX_APPS} программ"));
        return;
    }
    chosen.insert(path);
}

pub fn render(shell: &mut Shell, _window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    let chosen = shell.collector.chosen.clone();
    apps::refresh(shell, &chosen);

    if let Some(reply) = shell.collector.action.take() {
        match reply {
            Ok(status) => shell.collector.set_status(status),
            Err(error) => shell.err(error),
        }
    }
    if let Some(Ok(status)) = shell.collector.poll.take() {
        // A refresh that raced with start or stop must not undo it.
        if !shell.collector.action.busy() {
            shell.collector.set_status(status);
        }
    }
    let due = shell.collector.last_poll.is_none_or(|at| at.elapsed() >= POLL);
    if shell.collector.status.recording && due && !shell.collector.action.busy() {
        let bg = shell.bg.clone();
        shell.collector.request(&bg);
    }

    let recording = shell.collector.status.recording;
    let mut page = div().flex().flex_col().gap_4();
    if !shell.elevated {
        page = page.child(theme::banner(
            "Нужны права администратора",
            "Запись соединений идёт через драйвер WinDivert, как и обход, и требует прав администратора.",
            theme::WARN,
        ));
    }
    page = page.child(record_card(shell, cx));
    if recording {
        page = page.child(watched_card(shell));
    }
    // The result goes above the long program list: after a recording it
    // is what the user came for.
    if !shell.collector.rows.is_empty() {
        page = page.child(result_card(shell, cx));
    }
    if recording {
        page
    } else {
        page.child(
            div()
                .flex()
                .items_start()
                .gap_4()
                .child(chosen_card(shell, cx))
                .child(apps::running_card(
                    shell,
                    &shell.collector.chosen,
                    "rec-running",
                    "Игра и её лаунчер — разные exe: отметьте оба. Программу можно запустить уже после начала записи.",
                    cx,
                    toggle_program,
                )),
        )
    }
}

fn record_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.collector;
    let status = &state.status;
    let busy_now = state.action.busy();

    let button = if busy_now {
        busy(if status.recording { "Останавливаем…" } else { "Открываем драйвер…" }).into_any_element()
    } else if status.recording {
        theme::danger_button("Остановить запись")
            .id("rec-stop")
            .on_click(cx.listener(|shell, _, _, cx| {
                let core = shell.core.clone();
                let bg = shell.bg.clone();
                shell.collector.action.run(&bg, async move { core.recorder_stop().await });
                cx.notify();
            }))
            .into_any_element()
    } else if shell.preview || state.chosen.is_empty() {
        theme::disabled_button("Начать запись").into_any_element()
    } else {
        theme::primary_button("Начать запись")
            .id("rec-start")
            .on_click(cx.listener(|shell, _, _, cx| {
                let paths: Vec<String> = shell.collector.chosen.iter().cloned().collect();
                // A new recording replaces the previous result.
                shell.collector.picks.clear();
                let core = shell.core.clone();
                let bg = shell.bg.clone();
                shell.collector.action.run(&bg, async move { core.recorder_start(paths).await });
                cx.notify();
            }))
            .into_any_element()
    };

    let counters = format!(
        "соединений: {} · адресов: {} · ответов DNS: {}",
        status.flows_seen,
        status.entries.len(),
        status.dns_answers
    );
    let mut card = if status.recording {
        let elapsed = status.elapsed_secs + state.status_at.elapsed().as_secs();
        let limit = status.limit_secs.max(1);
        theme::hero_card(theme::BAD, 0.10).child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(theme::dot(theme::BAD))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(theme::title("Идёт запись", 16.0))
                                .child(theme::mono(clock(elapsed.min(limit))).text_size(px(18.0)))
                                .child(theme::faint(format!("остановится сама через {}", clock(limit.saturating_sub(elapsed))))),
                        )
                        .child(theme::faint(counters)),
                )
                .child(button),
        )
    } else {
        let hint = if status.elapsed_secs > 0 || !status.entries.is_empty() {
            format!("Прошлая запись: {} · {counters}", theme::format_uptime(status.elapsed_secs))
        } else {
            "Выберите программы ниже и начните запись.".to_owned()
        };
        theme::card().child(theme::header("Запись соединений", Some(hint.into()), Some(button)))
    };

    if let Some(error) = &status.error {
        let text = if error.contains("time limit") {
            "Запись шла полчаса и остановилась сама. Найденное сохранено ниже.".to_owned()
        } else {
            format!("Запись остановлена: {error}")
        };
        card = card.child(theme::banner("Запись остановилась", text, theme::WARN));
    }
    if let Some(error) = &status.dns_error {
        card = card.child(theme::banner(
            "Имена не определяются",
            format!("Наблюдатель за ответами DNS не открылся ({error}). Адреса записываются без доменов."),
            theme::WARN,
        ));
    }
    if status.recording && status.flows_seen == 0 && status.elapsed_secs >= 10 {
        card = card.child(theme::muted(
            "Пока ни одного соединения. Запустите программу или сделайте в ней что-нибудь: соединения, открытые до начала записи, не видны.",
        ));
    }
    if status.truncated {
        card = card.child(theme::faint(format!(
            "Адресов больше, чем помещается в одну запись ({}): лишние не сохранены.",
            flow_recorder::MAX_ADDRESSES
        )));
    }
    card.child(theme::faint(
        "Видны только соединения, открытые во время записи: сначала включите её, потом запустите программу или перезайдите в игру. Имя у адреса появляется, если во время записи прошёл ответ DNS; у программ со своим шифрованным DNS и у адресов из кэша Windows останется только IP. Запись идёт в службе и продолжается при закрытом окне.",
    ))
}

/// The programs of the running recording, as a line of labels.
fn watched_card(shell: &Shell) -> impl IntoElement {
    let mut names = div().flex().flex_wrap().items_center().gap_2().child(theme::caps("ЗАПИСЫВАЕМ"));
    for path in &shell.collector.status.apps {
        names = names.child(theme::pill(apps::name_of(path), theme::TEXT_2));
    }
    theme::card().child(names)
}

fn chosen_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let chosen = &shell.collector.chosen;
    let mut card = theme::card()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(theme::caps("ЧЬИ СОЕДИНЕНИЯ ЗАПИСЫВАТЬ"))
                .child(theme::pill(chosen.len().to_string(), theme::TEXT_2)),
        )
        .child(theme::faint("Записываются соединения только этих программ."))
        .child(div().h(px(4.0)));
    if chosen.is_empty() {
        card = card.child(theme::muted("Пока пусто. Нажмите на программу справа, чтобы добавить её сюда."));
    }
    for (index, path) in chosen.iter().enumerate() {
        card = card.child(apps::program_row(
            shell,
            ("rec-chosen", index),
            apps::name_of(path),
            path.clone(),
            true,
            cx,
            toggle_program,
        ));
    }
    card.child(div().h(px(4.0)))
        .child(theme::divider())
        .child(theme::faint("Программа ещё не запущена? Добавьте её по полному пути к exe."))
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&shell.collector.path)))
                .child(
                    theme::button("Добавить")
                        .id("rec-add-path")
                        .on_click(cx.listener(|shell, _, window, cx| {
                            let path = text_of(&shell.collector.path, cx);
                            if !path.to_lowercase().ends_with(".exe") {
                                shell.err("Укажите полный путь к файлу .exe");
                                return;
                            }
                            let path = app_split::normalize_app_path(&path);
                            if !shell.collector.chosen.contains(&path) {
                                toggle_program(shell, path);
                            }
                            set_text(&shell.collector.path, "", window, cx);
                            cx.notify();
                        })),
                ),
        )
}

/// A square that is filled with a check mark when on.
fn check_box(on: bool) -> impl IntoElement {
    let accent = theme::accent();
    let mark = div()
        .size(px(18.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .border_1();
    if on {
        mark.bg(color(accent))
            .border_color(color(accent))
            .child(Icon::new(IconName::Check).size_3().text_color(color(theme::ON_ACCENT)))
    } else {
        mark.bg(color(theme::BG)).border_color(color(theme::BORDER))
    }
}

fn result_row(shell: &Shell, index: usize, row: &Target, cx: &mut Context<Shell>) -> impl IntoElement {
    let on = shell.collector.picked(row);
    let value = row.value.clone();

    let mut labels = div().flex().items_center().gap_2().min_w_0().child(
        theme::mono(row.value.clone())
            .text_size(px(13.5))
            .truncate()
            .text_color(color(if on { theme::TEXT } else { theme::TEXT_2 })),
    );
    if let Some(cdn) = &row.cdn {
        labels = labels.child(if row.named {
            theme::pill(format!("CDN · {cdn}"), theme::TEXT_3)
        } else {
            theme::pill(format!("ОБЩИЙ АДРЕС · {cdn}"), theme::WARN)
        });
    }
    if !row.named && row.cdn.is_none() {
        labels = labels.child(theme::pill("БЕЗ ИМЕНИ", theme::TEXT_3));
    }
    if !row.tcp {
        labels = labels.child(theme::pill("ТОЛЬКО UDP", theme::WARN));
    }

    let mut detail = Vec::new();
    if row.named {
        detail.push(addresses_text(row.addresses));
    }
    detail.push(row.ports.clone());
    detail.push(row.apps.join(", "));

    div()
        .id(("rec-row", index))
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py(px(7.0))
        .rounded(px(9.0))
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::RAISED)))
        .on_click(cx.listener(move |shell, _, _, cx| {
            shell.collector.picks.insert(value.clone(), !on);
            cx.notify();
        }))
        .child(check_box(on))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(labels)
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(color(theme::TEXT_3))
                        .truncate()
                        .child(detail.join(" · ")),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(12.5))
                .text_color(color(theme::TEXT_2))
                .child(format!("{} соед.", row.count)),
        )
}

fn result_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.collector;
    let domains = state.rows.iter().filter(|row| row.named).count();
    let bare = state.rows.len() - domains;
    let selected = state.selection().len();

    let controls = div()
        .flex()
        .items_center()
        .gap_4()
        .child(
            theme::link("Отметить все")
                .id("rec-all")
                .on_click(cx.listener(|shell, _, _, cx| {
                    set_all(shell, true);
                    cx.notify();
                })),
        )
        .child(
            theme::link("Снять все")
                .id("rec-none")
                .on_click(cx.listener(|shell, _, _, cx| {
                    set_all(shell, false);
                    cx.notify();
                })),
        )
        .child(
            theme::link("Как в начале")
                .id("rec-default")
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.collector.picks.clear();
                    cx.notify();
                })),
        );

    let mut card = theme::card().gap_2().child(theme::header(
        "Найденные адреса",
        Some(format!("Доменов: {domains} · адресов без имени: {bare} · отмечено: {selected}").into()),
        Some(controls.into_any_element()),
    ));
    let mut list = div().flex().flex_col().gap_2();
    for (index, row) in state.rows.iter().take(SHOWN).enumerate() {
        list = list.child(result_row(shell, index, row, cx));
    }
    card = card.child(theme::scroll_box("collector-rows", 460.0).child(list));
    if state.rows.len() > SHOWN {
        card = card.child(theme::faint(format!(
            "Показаны первые {SHOWN} из {}. Добавляются все отмеченные.",
            state.rows.len()
        )));
    }
    if state.rows.iter().any(|row| !row.named && row.cdn.is_some()) {
        card = card.child(theme::faint(
            "«Общий адрес» принадлежит крупной CDN: за ним тысячи чужих сайтов, и цепочка группы подействует на все. Такие адреса без имени по умолчанию не отмечены.",
        ));
    }
    if state.rows.iter().any(|row| !row.tcp) {
        card = card.child(theme::faint(
            "Группы сайтов действуют на TCP (TLS). Адреса, к которым программа ходит только по UDP, показаны для сведения и по умолчанию не отмечены.",
        ));
    }

    // Where the selection goes.
    let mut choice = theme::segments().flex_wrap();
    for (index, (id, name)) in state.groups.iter().enumerate() {
        let picked = id.clone();
        choice = choice.child(
            theme::segment(name.clone(), state.group.as_deref() == Some(id.as_str()))
                .id(("rec-group", index))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.collector.group = Some(picked.clone());
                    cx.notify();
                })),
        );
    }
    choice = choice.child(
        theme::segment("Новая группа", state.group.is_none())
            .id("rec-group-new")
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.collector.group = None;
                cx.notify();
            })),
    );
    let add = if shell.preview || selected == 0 {
        theme::disabled_button(format!("Добавить отмеченное: {selected}")).into_any_element()
    } else {
        theme::primary_button(format!("Добавить отмеченное: {selected}"))
            .id("rec-add")
            .on_click(cx.listener(|shell, _, window, cx| {
                add_selected(shell, window, cx);
                cx.notify();
            }))
            .into_any_element()
    };
    let mut target = div()
        .flex()
        .items_center()
        .gap_3()
        .child(theme::caps("В ГРУППУ"))
        .child(choice);
    if state.group.is_none() {
        target = target.child(field(&state.new_group, 240.0));
    }
    card.child(div().h(px(2.0)))
        .child(theme::divider())
        .child(
            target
                .child(div().flex_1())
                .child(
                    theme::link("Открыть группы")
                        .id("rec-open-groups")
                        .on_click(cx.listener(|shell, _, _, cx| shell.go(Page::Groups, cx))),
                )
                .child(add),
        )
        .child(theme::faint(
            "Домены попадут в список доменов группы, адреса без имени — в её список адресов. Цепочку обхода для группы выбирают на экране «Группы сайтов».",
        ))
}

/// Adds the checked rows to the chosen group (or a new one) and saves.
fn add_selected(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let values = shell.collector.selection();
    if values.is_empty() {
        return;
    }
    // The groups are read again: the other screen may have changed them.
    let mut set = SiteGroups::load();
    let (id, name) = match shell.collector.group.clone() {
        Some(id) => match set.groups.iter().find(|group| group.id == id) {
            Some(group) => (id, group.name.clone()),
            None => {
                shell.collector.load_groups();
                shell.err("Этой группы больше нет. Выберите другую.");
                return;
            }
        },
        None => {
            let name = text_of(&shell.collector.new_group, cx);
            match set.add(&name) {
                Ok(id) => (id, name),
                Err(error) => {
                    shell.err(error);
                    return;
                }
            }
        }
    };
    let report = match set.add_items(&id, &values.join(" ")) {
        Ok(report) => report,
        Err(error) => {
            shell.err(error);
            return;
        }
    };
    if let Err(error) = set.save() {
        shell.err(format!("Не удалось сохранить группы: {error}"));
        return;
    }

    // What went in is unchecked, so the rest is easy to see.
    for value in values.iter().filter(|value| !report.rejected.contains(value)) {
        shell.collector.picks.insert(value.clone(), false);
    }
    shell.collector.load_groups();
    shell.collector.group = Some(id.clone());
    shell.groups.select(&id);
    set_text(&shell.collector.new_group, "", window, cx);

    let already = values.len() - report.added - report.rejected.len();
    let mut text = format!("В группу «{name}» добавлено записей: {}", report.added);
    if already > 0 {
        text.push_str(&format!(", уже были в ней: {already}"));
    }
    if !report.moved_from.is_empty() {
        text.push_str(&format!(". Часть перенесена из групп: {}", report.moved_from.join(", ")));
    }
    text.push_str(". Цепочку для группы выберите на экране «Группы сайтов».");
    shell.ok(text);
    if !report.rejected.is_empty() {
        shell.err(format!(
            "Не добавлено (не подходит для списка или группа заполнена): {}",
            report.rejected.join(", ")
        ));
    }
}
