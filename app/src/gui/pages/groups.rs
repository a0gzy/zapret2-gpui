//! Site groups: sets of domains and addresses with their own chain.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, FontWeight, SharedString, Window};

use super::{field, new_input, set_text, text_of, toggle};
use crate::platform::process::LuaStrategy;
use crate::shell::Shell;
use crate::site_groups::{SiteGroup, SiteGroups, PRESETS};
use crate::strategy_grid::History;
use crate::engine::flowseal2::NamedChain;
use crate::strategy_mix::{self, Chain, Slot};
use crate::theme::{self, color};

/// Id of the saved profile built from the groups.
const PROFILE_ID: &str = "site-groups";
/// Entries of a group drawn at once.
const SHOWN: usize = 60;

pub struct State {
    set: SiteGroups,
    /// Group whose card is open.
    selected: Option<String>,
    /// Chains offered to a group: the best known ones first.
    options: Vec<Chain>,
    /// Chains of the Flowseal strategies, offered under their names.
    named: Vec<NamedChain>,
    new_name: Entity<InputState>,
    new_item: Entity<InputState>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            set: SiteGroups::default(),
            selected: None,
            options: Vec::new(),
            named: Vec::new(),
            new_name: new_input("Название: игра, сервис, работа", window, cx),
            new_item: new_input("Домены и IP через пробел или запятую", window, cx),
        }
    }

    /// Opens the card of a group the next time the screen is shown.
    pub fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
    }

    /// Reads the groups and the chains to offer. A harmless read: it
    /// runs in the layout-check mode too, where an empty set is replaced
    /// by a sample.
    pub fn load(&mut self, preview: bool) {
        self.set = SiteGroups::load();
        if preview && self.set.groups.is_empty() {
            self.set = sample();
        }
        if self.selected.is_none() {
            self.selected = self.set.groups.first().map(|g| g.id.clone());
        }
        self.named = crate::engine::flowseal2::tls_chains();
        self.named.retain(|n| crate::site_groups::chain_storable(&n.chain));
        // What a strategy already offers under its name is not repeated
        // in the technical list.
        self.options = chain_options(&self.set)
            .into_iter()
            .filter(|chain| self.named.iter().all(|n| &n.chain != chain))
            .collect();
    }
}

/// What the layout check shows when the user has no groups yet.
fn sample() -> SiteGroups {
    let mut set = SiteGroups::default();
    if let Ok(id) = set.add("Игра (пример)") {
        let _ = set.add_items(&id, "riotgames.com leagueoflegends.com 162.249.72.0/24");
        if let Some(group) = set.get_mut(&id) {
            group.chain = strategy_mix::candidates(Slot::General).into_iter().nth(1);
            group.tune = true;
            group.last_ms = Some(180);
        }
    }
    if let Ok(id) = set.add("Работа (пример)") {
        let _ = set.add_items(&id, "example-vpn.com");
    }
    set
}

/// Chains a group can pick: those the groups already use, the best of
/// each built-in slot from the generator history, then the most widely
/// used chains of the shipped presets.
fn chain_options(set: &SiteGroups) -> Vec<Chain> {
    let history = History::load();
    let mut out: Vec<Chain> = set.groups.iter().filter_map(|g| g.chain.clone()).collect();
    for slot in [Slot::General, Slot::Youtube, Slot::Discord] {
        if let Some(best) = history.best(&strategy_mix::key(slot, &Vec::new())) {
            out.push(best.split(' ').map(str::to_owned).collect());
        }
    }
    out.extend(strategy_mix::candidates(Slot::General).into_iter().take(8));
    out.extend(strategy_mix::candidates(Slot::Youtube).into_iter().take(3));
    // Chains that differ only in the fooling read the same on a button:
    // one of each is offered.
    let mut seen = std::collections::HashSet::new();
    out.retain(|chain| !chain.is_empty() && seen.insert(strategy_mix::label(chain)));
    out.truncate(14);
    out
}

/// Writes the groups to disk (not in the layout-check mode).
fn commit(shell: &mut Shell) {
    if shell.preview {
        return;
    }
    if let Err(error) = shell.groups.set.save() {
        shell.err(format!("Не удалось сохранить группы: {error}"));
    }
}

/// Builds the config from the best known chains and the groups and
/// saves it as a custom profile; returns the profile id.
fn save_profile(shell: &mut Shell) -> Option<String> {
    let (args, label) = match crate::tuning::compose_config(&shell.groups.set) {
        Ok(built) => built,
        Err(error) => {
            shell.err(format!("Не удалось собрать конфиг: {error}"));
            return None;
        }
    };
    let active = shell.groups.set.groups.iter().filter(|g| g.active()).count();
    let profile = LuaStrategy {
        id: PROFILE_ID.to_owned(),
        name: "Мой конфиг с группами".to_owned(),
        filename: String::new(),
        path: Default::default(),
        size_bytes: 0,
        description: format!("Групп сайтов: {active}. {label}"),
        engine: "winws2".to_owned(),
        category: "custom".to_owned(),
        custom_args: Some(args),
    };
    match crate::platform::custom_profiles::save_custom_profile(profile) {
        Ok(()) => {
            shell.reload_strategies();
            Some(PROFILE_ID.to_owned())
        }
        Err(error) => {
            shell.err(error);
            None
        }
    }
}

pub fn render(shell: &mut Shell, _window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    let mut page = div().flex().flex_col().gap_4().child(intro_card(shell, cx));
    let groups = shell.groups.set.groups.clone();
    if groups.is_empty() {
        page = page.child(theme::card().child(theme::muted(
            "Групп пока нет. Создайте группу, добавьте в неё домены игры или сервиса и выберите цепочку: в конфиге у неё будет свой профиль, отдельно от YouTube, Discord и остальных сайтов.",
        )));
    }
    for (index, group) in groups.iter().enumerate() {
        let open = shell.groups.selected.as_deref() == Some(group.id.as_str());
        page = page.child(group_card(shell, index, group, open, cx));
    }
    page
}

fn intro_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let has_active = shell.groups.set.groups.iter().any(SiteGroup::active);
    let build = |label: &'static str, id: &'static str, start: bool, primary: bool, cx: &mut Context<Shell>| {
        if shell.preview || !has_active {
            return theme::disabled_button(label).into_any_element();
        }
        let base = if primary { theme::primary_button(label) } else { theme::button(label) };
        base.id(id)
            .on_click(cx.listener(move |shell, _, _, cx| {
                if let Some(profile) = save_profile(shell) {
                    if start {
                        let core = shell.core.clone();
                        shell.bg.run(async move { core.start(Some(profile)).await });
                        shell.ok("Конфиг с группами собран, включаем обход на нём");
                    } else {
                        shell.ok("Конфиг сохранён: «Стратегии» → «Свои» → «Мой конфиг с группами»");
                    }
                }
                cx.notify();
            }))
            .into_any_element()
    };
    theme::card()
        .child(theme::header(
            "Свои группы сайтов",
            Some(
                "У каждой группы свой профиль в конфиге и своя цепочка обхода. Группы стоят перед YouTube, Discord и общими списками, поэтому для их доменов действует цепочка группы. Домен или адрес может быть только в одной группе."
                    .into(),
            ),
            None,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(field(&shell.groups.new_name, 300.0))
                .child(
                    theme::button("Добавить группу")
                        .id("groups-add")
                        .on_click(cx.listener(|shell, _, window, cx| {
                            let name = text_of(&shell.groups.new_name, cx);
                            match shell.groups.set.add(&name) {
                                Ok(id) => {
                                    shell.groups.selected = Some(id);
                                    set_text(&shell.groups.new_name, "", window, cx);
                                    commit(shell);
                                }
                                Err(error) => shell.err(error),
                            }
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(build("Сохранить конфиг", "groups-save", false, false, cx))
                .child(build("Собрать и включить", "groups-start", true, true, cx)),
        )
        .child(presets_row(shell, cx))
        .child(theme::faint(
            "Конфиг собирается из лучших цепочек, найденных генератором на экране «Подбор» (пока он не запускался — из цепочек флагмана), и ваших групп. Группы с отметкой «Подбирать» генератор проверяет сам и запоминает для них лучшую цепочку.",
        ))
}

/// A chain as the user knows it: the name of the Flowseal strategy it
/// comes from, or its short technical form.
fn chain_label(named: &[NamedChain], chain: &Chain) -> String {
    match named.iter().find(|n| &n.chain == chain) {
        Some(known) => known.label(),
        None => strategy_mix::label(chain),
    }
}

fn chain_text(named: &[NamedChain], group: &SiteGroup) -> String {
    match &group.chain {
        Some(chain) => chain_label(named, chain),
        None => "как у остальных сайтов".to_owned(),
    }
}

fn group_card(
    shell: &Shell,
    index: usize,
    group: &SiteGroup,
    open: bool,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let id = group.id.clone();
    let count = group.domains.len() + group.ips.len();
    let state_pill = if !group.enabled {
        theme::pill("ВЫКЛ", theme::TEXT_3)
    } else if count == 0 {
        theme::pill("ПУСТО", theme::WARN)
    } else {
        theme::pill("В КОНФИГЕ", theme::GOOD)
    };

    let select_id = id.clone();
    let toggle_id = id.clone();
    let head = div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .id(("group-head", index))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.groups.selected = if shell.groups.selected.as_deref() == Some(select_id.as_str()) {
                        None
                    } else {
                        Some(select_id.clone())
                    };
                    cx.notify();
                }))
                .child(theme::title(group.name.clone(), 16.0))
                .child(state_pill)
                .child(theme::faint(format!(
                    "записей: {count} · цепочка: {}{}",
                    chain_text(&shell.groups.named, group),
                    group.last_ms.map_or_else(String::new, |ms| format!(" · {ms} мс"))
                ))),
        )
        .child(toggle(("group-on", index), group.enabled, cx, move |shell, on, _| {
            if let Some(group) = shell.groups.set.get_mut(&toggle_id) {
                group.enabled = on;
            }
            commit(shell);
        }));

    let mut card = theme::card().child(head);
    if !open {
        return card;
    }
    card = card.child(theme::divider());

    // Entries.
    let add_id = id.clone();
    card = card.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(field(&shell.groups.new_item, 420.0))
            .child(
                theme::primary_button("Добавить")
                    .id(("group-add-item", index))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        let raw = text_of(&shell.groups.new_item, cx);
                        if raw.is_empty() {
                            return;
                        }
                        match shell.groups.set.add_items(&add_id, &raw) {
                            Ok(report) => {
                                set_text(&shell.groups.new_item, "", window, cx);
                                commit(shell);
                                if !report.rejected.is_empty() {
                                    shell.err(format!(
                                        "Не добавлено (не домен и не адрес, либо группа заполнена): {}",
                                        report.rejected.join(", ")
                                    ));
                                }
                                if !report.moved_from.is_empty() {
                                    shell.ok(format!(
                                        "Часть записей перенесена из групп: {}",
                                        report.moved_from.join(", ")
                                    ));
                                }
                            }
                            Err(error) => shell.err(error),
                        }
                        cx.notify();
                    })),
            ),
    );
    if count == 0 {
        card = card.child(theme::faint(
            "Добавьте домены (example.com покрывает и поддомены) или адреса и подсети для соединений без имени.",
        ));
    } else {
        let mut items = div().flex().flex_wrap().gap_2();
        let entries = group.domains.iter().chain(group.ips.iter());
        for (n, value) in entries.take(SHOWN).enumerate() {
            let remove_id = id.clone();
            let removed = value.clone();
            let check = n == 0 && !group.domains.is_empty();
            items = items.child(
                div()
                    .id(("group-item", index * 1000 + n))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(26.0))
                    .rounded(px(7.0))
                    .bg(color(theme::RAISED))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.groups.set.remove_item(&remove_id, &removed);
                        commit(shell);
                        cx.notify();
                    }))
                    .child(theme::mono(value.clone()).text_size(px(12.5)))
                    .when(check, |item| item.child(theme::pill("ПРОВЕРКА", theme::accent())))
                    .child(div().text_size(px(12.0)).text_color(color(theme::TEXT_3)).child("×")),
            );
        }
        card = card.child(theme::scroll_box(("group-items", index), 230.0).child(items));
        if count > SHOWN {
            card = card.child(theme::faint(format!("Показаны первые {SHOWN} из {count}.")));
        }
        card = card.child(theme::faint(
            "Нажатие на запись убирает её. По первому домену генератор проверяет группу.",
        ));
    }

    // Chain.
    card = card.child(theme::divider()).child(
        div()
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .child("Цепочка обхода"),
    );
    // One button per choice; `n` keeps the ids apart across the rows.
    let mut n = 0;
    let mut choice_button = |label: String, choice: Option<Chain>, cx: &mut Context<Shell>| {
        n += 1;
        let active = group.chain == choice;
        let chain_id = id.clone();
        theme::segment(label, active)
            .id(("group-chain", index * 100 + n))
            .when(!active, |item| item.bg(color(theme::RAISED)))
            .when(active, |item| item.border_1().border_color(color(theme::accent())))
            .on_click(cx.listener(move |shell, _, _, cx| {
                if let Some(group) = shell.groups.set.get_mut(&chain_id) {
                    if group.chain != choice {
                        group.chain = choice.clone();
                        group.last_ms = None;
                    }
                }
                commit(shell);
                cx.notify();
            }))
    };
    card = card.child(
        div()
            .flex()
            .child(choice_button("Как у остальных сайтов".to_owned(), None, cx)),
    );
    if !shell.groups.named.is_empty() {
        let mut named = div().flex().flex_wrap().gap_2();
        for known in &shell.groups.named {
            named = named.child(choice_button(known.label(), Some(known.chain.clone()), cx));
        }
        card = card
            .child(theme::faint("Как в стратегии Flowseal (её цепочка для сайтов из списков):"))
            .child(named);
    }
    if !shell.groups.options.is_empty() {
        let mut technical = div().flex().flex_wrap().gap_2();
        for chain in &shell.groups.options {
            technical = technical.child(choice_button(strategy_mix::label(chain), Some(chain.clone()), cx));
        }
        card = card
            .child(theme::faint("Цепочки генератора и готовых конфигов zapret2:"))
            .child(technical);
    }
    if let Some(chain) = &group.chain {
        card = card.child(theme::mono(chain.join("  ")).text_size(px(11.5)).text_color(color(theme::TEXT_3)));
    }

    // Generator and removal.
    let tune_id = id.clone();
    let delete_id = id;
    card.child(theme::divider())
        .child(theme::setting_row(
            "Подбирать в генераторе",
            "Генератор на экране «Подбор» переберёт цепочки для этой группы, проверяя её первый домен, и сохранит лучшую.",
            toggle(("group-tune", index), group.tune, cx, move |shell, on, _| {
                if let Some(group) = shell.groups.set.get_mut(&tune_id) {
                    group.tune = on;
                }
                commit(shell);
            }),
        ))
        .child(
            div().flex().child(div().flex_1()).child(
                theme::danger_button("Удалить группу")
                    .id(("group-delete", index))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.groups.set.remove(&delete_id);
                        shell.groups.selected = None;
                        commit(shell);
                        cx.notify();
                    })),
            ),
        )
}

/// Ready-made groups: one click creates the group (or fills it up).
fn presets_row(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let mut chips = div().flex().flex_wrap().gap_2();
    for (index, preset) in PRESETS.iter().enumerate() {
        chips = chips.child(
            theme::chip(preset.name, shell.groups.set.has_preset(index))
                .id(SharedString::from(format!("groups-preset-{index}")))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    match shell.groups.set.add_preset(index) {
                        Ok((id, report)) => {
                            shell.groups.selected = Some(id);
                            commit(shell);
                            let name = PRESETS[index].name;
                            let mut text = if report.added > 0 {
                                format!("Группа «{name}»: добавлено {}", report.added)
                            } else {
                                format!("Группа «{name}» уже полная")
                            };
                            if !report.moved_from.is_empty() {
                                text.push_str(&format!(", перенесено из: {}", report.moved_from.join(", ")));
                            }
                            shell.ok(text);
                        }
                        Err(error) => shell.err(error),
                    }
                    cx.notify();
                })),
        );
    }
    let hints: Vec<String> = PRESETS.iter().map(|p| format!("{} — {}", p.name, p.hint)).collect();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(theme::muted("Готовые группы"))
        .child(chips)
        .child(theme::faint(format!(
            "Наборы по спискам ByeByeDPI и Flowseal. Нажатие создаёт группу или дополняет её, дальше выберите ей цепочку. {}.",
            hints.join("; ")
        )))
}
