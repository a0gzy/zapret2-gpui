//! "DoH для сервисов": the local DoH forwarder of the service. Chosen
//! domains (sets) go through a DoH server of their own, the rest of the
//! system keeps its DNS. Drawn as a tab of "DNS и hosts".

use std::time::{Duration, Instant};

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, FontWeight, SharedString, Window};

use super::{busy, field, new_input, set_text, text_of, toggle};
use crate::engine::doh_resolver::{self, DohConfig, DohSet, DohStatus};
use crate::shell::{Background, Shell, Slot};
use crate::theme::{self, color};

/// How often the counters are refreshed while the tab is open.
const POLL: Duration = Duration::from_secs(3);
/// Where fresh "smart DNS" addresses are announced.
const FRESH_ADDRESSES: &str = "https://t.me/Inter_net_Helper";

type Reply = Result<DohStatus, String>;

pub struct State {
    config: DohConfig,
    status: DohStatus,
    poll: Slot<Reply>,
    /// Start, stop or test in flight.
    action: Slot<Reply>,
    last_poll: Option<Instant>,
    /// Set being edited: Some(None) = a new one.
    editing: Option<Option<String>>,
    edit_name: Entity<InputState>,
    edit_url: Entity<InputState>,
    edit_ip: Entity<InputState>,
    edit_domains: Entity<InputState>,
    test_name: Entity<InputState>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            config: DohConfig::load(),
            status: DohStatus::default(),
            poll: Slot::default(),
            action: Slot::default(),
            last_poll: None,
            editing: None,
            edit_name: new_input("Название набора", window, cx),
            edit_url: new_input("https://…/dns-query", window, cx),
            edit_ip: new_input("IP сервера (необязательно)", window, cx),
            edit_domains: new_input("chatgpt.com, openai.com, …", window, cx),
            test_name: new_input("chatgpt.com", window, cx),
        }
    }

    /// Called when the screen opens.
    pub fn load(&mut self, bg: &Background) {
        self.config = DohConfig::load();
        self.request(bg);
    }

    fn request(&mut self, bg: &Background) {
        if self.poll.busy() {
            return;
        }
        self.last_poll = Some(Instant::now());
        let core = bg.core.clone();
        self.poll.run(bg, async move { core.doh_status().await });
    }
}

/// Collects finished background work; refreshes the counters.
pub fn poll(shell: &mut Shell) {
    if let Some(result) = shell.network.doh.poll.take() {
        if let Ok(status) = result {
            shell.network.doh.status = status;
        }
    }
    if let Some(result) = shell.network.doh.action.take() {
        match result {
            Ok(status) => shell.network.doh.status = status,
            Err(error) => shell.err(error),
        }
        shell.network.doh.config = DohConfig::load();
    }
    let state = &shell.network.doh;
    let due = state.last_poll.is_none_or(|at| at.elapsed() >= POLL);
    if state.status.running && due && !state.action.busy() {
        let bg = shell.bg.clone();
        shell.network.doh.request(&bg);
    }
}

/// Starts the forwarder (or restarts it with the saved sets).
fn start(shell: &mut Shell) {
    let core = shell.core.clone();
    shell.network.doh.action.run(&shell.bg, async move { core.doh_start().await });
}

fn stop(shell: &mut Shell) {
    let core = shell.core.clone();
    shell.network.doh.action.run(&shell.bg, async move { core.doh_stop().await });
}

/// Saves the set list; a running forwarder picks it up at once.
fn save(shell: &mut Shell, config: DohConfig) -> bool {
    match config.save() {
        Ok(()) => {
            shell.network.doh.config = config;
            if shell.network.doh.status.running && !shell.network.doh.action.busy() {
                start(shell);
            }
            true
        }
        Err(error) => {
            shell.err(error);
            false
        }
    }
}

/// Host part of a DoH URL, for short messages.
fn server_host(url: &str) -> &str {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    rest.split('/').next().unwrap_or(rest)
}

fn open_editor(shell: &mut Shell, id: Option<String>, window: &mut Window, cx: &mut Context<Shell>) {
    let state = &shell.network.doh;
    let set = id
        .as_ref()
        .and_then(|id| state.config.sets.iter().find(|s| &s.id == id))
        .cloned();
    let (name, url, ip, domains) = match &set {
        Some(set) => (
            set.name.clone(),
            set.servers().join(", "),
            set.bootstrap_ip.clone(),
            set.domains.join(", "),
        ),
        None => (String::new(), doh_resolver::builtin_set().servers().join(", "), String::new(), String::new()),
    };
    set_text(&state.edit_name, name, window, cx);
    set_text(&state.edit_url, url, window, cx);
    set_text(&state.edit_ip, ip, window, cx);
    set_text(&state.edit_domains, domains, window, cx);
    shell.network.doh.editing = Some(id);
}

fn save_editor(shell: &mut Shell, cx: &mut Context<Shell>) {
    let state = &shell.network.doh;
    let Some(editing) = state.editing.clone() else {
        return;
    };
    let (domains, bad) = doh_resolver::parse_domains(&text_of(&state.edit_domains, cx));
    if !bad.is_empty() {
        shell.err(format!("Это не доменные имена: {}", bad.join(", ")));
        return;
    }
    if domains.is_empty() {
        shell.err("Добавьте хотя бы один домен");
        return;
    }
    let mut config = state.config.clone();
    let id = editing.clone().unwrap_or_else(|| config.new_id());
    let enabled = config.sets.iter().find(|s| s.id == id).is_none_or(|s| s.enabled);
    let mut servers = doh_resolver::split_servers(&text_of(&state.edit_url, cx)).into_iter();
    let Some(url) = servers.next() else {
        shell.err("Укажите адрес DoH-сервера");
        return;
    };
    let candidate = DohSet {
        id: id.clone(),
        name: text_of(&state.edit_name, cx),
        url,
        fallback_urls: servers.collect(),
        bootstrap_ip: text_of(&state.edit_ip, cx),
        domains,
        enabled,
    };
    let set = match doh_resolver::validate_set(&candidate) {
        Ok(set) => set,
        Err(error) => {
            shell.err(error);
            return;
        }
    };
    match config.sets.iter_mut().find(|s| s.id == id) {
        Some(existing) => *existing = set,
        None => {
            if config.sets.len() >= doh_resolver::MAX_SETS {
                shell.err(format!("Наборов не больше {}", doh_resolver::MAX_SETS));
                return;
            }
            config.sets.push(set);
        }
    }
    if save(shell, config) {
        shell.network.doh.editing = None;
        shell.ok("Набор сохранён");
    }
}

pub fn render(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    let _ = window;
    poll(shell);
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(main_card(shell, cx))
        .child(sets_card(shell, cx))
}

fn main_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.network.doh;
    let status = &state.status;
    let working = state.action.busy();
    let can = shell.elevated && !working && !shell.preview;

    let switch = toggle("doh-enabled", status.running, cx, move |shell, on, _| {
        if !can {
            return;
        }
        if on {
            start(shell);
        } else {
            stop(shell);
        }
    });

    let mut card = theme::card().child(theme::header(
        "DoH для сервисов",
        Some(
            "Служба сама отвечает на DNS-запросы выбранных доменов через их DoH-сервер. \
             Остальная система остаётся на своём DNS. Работает и в Windows 10."
                .into(),
        ),
        Some(switch.into_any_element()),
    ));

    if working {
        card = card.child(busy("Применяем…"));
    } else if status.running {
        let mut line = div().flex().items_center().gap_2().flex_wrap().child(theme::pill("РАБОТАЕТ", theme::GOOD));
        line = line.child(theme::faint(format!(
            "{}:53 · наборов {} · доменов {} · запросов {} · из кэша {} · ошибок {}",
            status.listen.as_deref().unwrap_or("?"),
            status.sets.len(),
            status.domains,
            status.queries,
            status.cache_hits,
            status.failures,
        )));
        card = card.child(line);
    } else if shell.preview {
        card = card.child(theme::faint("Предпросмотр: служба не опрашивается."));
    } else {
        card = card.child(theme::faint("Выключено."));
    }
    if let Some(error) = &status.last_error {
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(color(theme::WARN))
                .child(error.clone()),
        );
    }

    // Test row.
    let test_button = if can {
        theme::button("Проверить")
            .id("doh-test")
            .on_click(cx.listener(|shell, _, _, cx| {
                let mut name = text_of(&shell.network.doh.test_name, cx);
                if name.is_empty() {
                    name = "chatgpt.com".to_owned();
                }
                let core = shell.core.clone();
                shell
                    .network
                    .doh
                    .action
                    .run(&shell.bg, async move { core.doh_test(name).await });
                cx.notify();
            }))
            .into_any_element()
    } else {
        theme::disabled_button("Проверить").into_any_element()
    };
    card = card.child(theme::divider()).child(theme::setting_row(
        "Проверка",
        "Спросить адрес имени напрямую у DoH-сервера его набора.",
        div().flex().gap_2().child(field(&state.test_name, 200.0)).child(test_button),
    ));
    if let Some(test) = &status.last_test {
        let (text, hex) = match &test.error {
            None => (
                format!(
                    "{} → {} за {} мс (набор «{}», сервер {})",
                    test.name,
                    test.addresses.join(", "),
                    test.ms,
                    test.set_name,
                    server_host(&test.server)
                ),
                theme::GOOD,
            ),
            Some(error) => (
                format!("{}: {} ({} мс, сервер {})", test.name, error, test.ms, server_host(&test.server)),
                theme::WARN,
            ),
        };
        card = card.child(div().text_size(px(13.0)).text_color(color(hex)).child(text));
    }
    card.child(theme::faint(
        "Браузеры со своим DoH (Chrome, Firefox с «Безопасным DNS») спрашивают адреса сами — для них выключите «Безопасный DNS» или укажите там тот же сервер.",
    ))
}

fn sets_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.network.doh;
    let editable = !state.action.busy();
    let mut card = theme::card().child(theme::header(
        "Наборы",
        Some("Набор — это домены и DoH-серверы, которые знают для них рабочие адреса. Поддомены входят сами.".into()),
        Some(if editable && state.editing.is_none() {
            theme::button("Добавить набор")
                .id("doh-add")
                .on_click(cx.listener(|shell, _, window, cx| {
                    open_editor(shell, None, window, cx);
                    cx.notify();
                }))
                .into_any_element()
        } else {
            theme::disabled_button("Добавить набор").into_any_element()
        }),
    ));

    if state.editing == Some(None) {
        card = card.child(editor(shell, cx));
    }
    if state.config.sets.is_empty() && state.editing.is_none() {
        card = card.child(theme::faint("Наборов нет."));
    }
    for set in &state.config.sets {
        if state.editing.as_ref() == Some(&Some(set.id.clone())) {
            card = card.child(editor(shell, cx));
            continue;
        }
        card = card.child(set_tile(shell, set, editable, cx));
    }
    card.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(theme::faint("Свежие адреса смарт DNS:"))
            .child(
                theme::link("t.me/Inter_net_Helper")
                    .id("doh-fresh")
                    .on_click(|_, _, cx| cx.open_url(FRESH_ADDRESSES)),
            ),
    )
}

fn set_tile(shell: &Shell, set: &DohSet, editable: bool, cx: &mut Context<Shell>) -> impl IntoElement {
    let id = set.id.clone();
    let mut name = div().flex().items_center().gap_2().child(
        div()
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(set.name.clone()),
    );
    if !set.enabled {
        name = name.child(theme::pill("ВЫКЛ", theme::TEXT_3));
    }
    let preview: Vec<&str> = set.domains.iter().take(6).map(String::as_str).collect();
    let more = set.domains.len().saturating_sub(preview.len());
    let domains = if more > 0 {
        format!("{} и ещё {more}", preview.join(", "))
    } else {
        preview.join(", ")
    };
    let switch_id = id.clone();
    let enabled_switch = toggle(
        SharedString::from(format!("doh-set-on-{id}")),
        set.enabled,
        cx,
        move |shell, on, _| {
            if !editable {
                return;
            }
            let mut config = shell.network.doh.config.clone();
            if let Some(set) = config.sets.iter_mut().find(|s| s.id == switch_id) {
                set.enabled = on;
            }
            save(shell, config);
        },
    );
    let edit_id = id.clone();
    let remove_id = id.clone();
    let controls = div()
        .flex()
        .items_center()
        .gap_2()
        .child(enabled_switch)
        .child(if editable && shell.network.doh.editing.is_none() {
            theme::button("Изменить")
                .id(SharedString::from(format!("doh-edit-{id}")))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    open_editor(shell, Some(edit_id.clone()), window, cx);
                    cx.notify();
                }))
                .into_any_element()
        } else {
            theme::disabled_button("Изменить").into_any_element()
        })
        .child(if editable {
            theme::danger_button("Удалить")
                .id(SharedString::from(format!("doh-del-{id}")))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    let mut config = shell.network.doh.config.clone();
                    config.sets.retain(|s| s.id != remove_id);
                    let now_empty = !config.sets.iter().any(|s| s.enabled);
                    if save(shell, config) && now_empty && shell.network.doh.status.running {
                        stop(shell);
                    }
                    cx.notify();
                }))
                .into_any_element()
        } else {
            theme::disabled_button("Удалить").into_any_element()
        });

    let mut server = if set.bootstrap_ip.is_empty() {
        set.url.clone()
    } else {
        format!("{} · {}", set.url, set.bootstrap_ip)
    };
    if !set.fallback_urls.is_empty() {
        server.push_str(&format!(" + запасных: {}", set.fallback_urls.len()));
    }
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
                    .child(theme::mono(server))
                    .child(theme::faint(format!("Доменов: {} — {domains}", set.domains.len()))),
            )
            .child(div().flex_none().child(controls)),
    )
}

fn editor(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.network.doh;
    let row = |label: &'static str, input: &Entity<InputState>| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().w(px(120.0)).flex_none().child(theme::muted(label)))
            .child(div().flex_1().min_w_0().child(Input::new(input)))
    };
    theme::tile()
        .child(row("Название", &state.edit_name))
        .child(row("Серверы DoH", &state.edit_url))
        .child(row("IP сервера", &state.edit_ip))
        .child(row("Домены", &state.edit_domains))
        .child(theme::faint(
            "Серверы и домены — через запятую или пробел. Первый сервер основной, остальные запасные: если сервер не отвечает или отдаёт 0.0.0.0, служба спрашивает следующий. Поддомены входят сами. IP сервера (только для первого) нужен, если его имя не находится обычным DNS.",
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    theme::primary_button("Сохранить")
                        .id("doh-editor-save")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            save_editor(shell, cx);
                            cx.notify();
                        })),
                )
                .child(
                    theme::button("Отмена")
                        .id("doh-editor-cancel")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.network.doh.editing = None;
                            cx.notify();
                        })),
                ),
        )
}
