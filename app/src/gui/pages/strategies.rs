//! Installed strategies: pick one and switch the bypass to it.

use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, FontWeight};

use crate::backend::Snapshot;
use crate::platform::process::LuaStrategy;
use crate::shell::{Page, Shell};
use crate::theme::{self, color};

/// Groups in display order with their captions.
const FAMILIES: [(&str, fn(&LuaStrategy) -> bool); 4] = [
    ("zapret2", |s| {
        s.category != "custom" && s.category != "flowseal" && !s.id.starts_with("kinlay0-")
    }),
    ("kinlay0", |s| s.category != "custom" && s.id.starts_with("kinlay0-")),
    ("zapret1 · Flowseal", |s| s.category == "flowseal"),
    ("Свои конфиги", |s| s.category == "custom"),
];

pub fn render(shell: &mut Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let running = snap.link.running();
    let active = snap.link.active_strategy().map(str::to_owned);
    let custom_run = snap.link.status().is_some_and(|s| s.active_custom_args);
    let chosen = active
        .clone()
        .or_else(|| crate::platform::settings::load_settings().last_strategy_id);

    let mut page = div().flex().flex_col().gap_4().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(theme::muted(
                "Стратегия — это набор приёмов, которыми движок обходит блокировку. У разных провайдеров работают разные.",
            ).flex_1().min_w_0())
            .child(
                theme::primary_button("Подобрать автоматически")
                    .id("strategies-tune")
                    .flex_none()
                    .on_click(cx.listener(|shell, _, _, cx| shell.go(Page::Tuning, cx))),
            ),
    );

    // One tab per family; the first visit opens the family of the
    // strategy in use.
    if !shell.tabs.contains_key(&Page::Strategies) {
        let family = chosen
            .as_deref()
            .and_then(|id| shell.strategies.iter().find(|s| s.id == id))
            .and_then(|s| FAMILIES.iter().position(|(_, belongs)| belongs(s)))
            .unwrap_or(0);
        shell.tabs.insert(Page::Strategies, family);
    }
    let labels: Vec<(&'static str, Option<usize>)> = FAMILIES
        .iter()
        .map(|(caption, belongs)| {
            (*caption, Some(shell.strategies.iter().filter(|s| belongs(s)).count()))
        })
        .collect();
    page = page.child(super::tab_strip(shell, &labels, cx));
    let (_, belongs) = FAMILIES[super::tab_of(shell).min(FAMILIES.len() - 1)];
    let members: Vec<LuaStrategy> = shell
        .strategies
        .iter()
        .filter(|s| belongs(s))
        .cloned()
        .collect();
    let mut group = div().flex().flex_col().gap_2();
    if members.is_empty() && !shell.strategies.is_empty() {
        group = group.child(theme::card().child(theme::muted(
            "Здесь пока пусто. Свои конфиги появляются после «Подбор → Создать свой конфиг».",
        )));
    }
    for strategy in members {
        let is_chosen = chosen.as_deref() == Some(strategy.id.as_str());
        let is_running = running && !custom_run && active.as_deref() == Some(strategy.id.as_str());
        group = group.child(row(shell, strategy, is_chosen, is_running, cx));
    }
    page = page.child(group);
    if shell.strategies.is_empty() {
        page = page.child(
            theme::card().child(theme::muted("Стратегии не найдены: рядом с программой нет папки strategies.")),
        );
    }
    page
}

fn row(
    shell: &Shell,
    strategy: LuaStrategy,
    chosen: bool,
    running: bool,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let core = shell.core.clone();
    let id = strategy.id.clone();
    let mut name_line = div().flex().items_center().gap_2().child(
        div()
            .text_size(px(14.5))
            .font_weight(FontWeight::SEMIBOLD)
            .child(strategy.name.clone()),
    );
    if running {
        name_line = name_line.child(theme::pill("РАБОТАЕТ", theme::GOOD));
    } else if chosen {
        name_line = name_line.child(theme::pill("ВЫБРАНА", theme::accent()));
    }

    let mut text = div().flex_1().min_w_0().flex().flex_col().gap_1().child(name_line);
    if !strategy.description.is_empty() {
        text = text.child(theme::faint(strategy.description.clone()));
    }

    let mut card = div()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py_3()
        .rounded(px(10.0))
        .bg(color(theme::SURFACE))
        .border_1()
        .border_color(if running {
            theme::tint(theme::GOOD, 0.5)
        } else {
            color(theme::BORDER).into()
        })
        .child(text);
    if !running {
        card = card.child(
            theme::button("Включить")
                .id(gpui_kit::SharedString::from(format!("start-{id}")))
                .flex_none()
                .on_click(cx.listener(move |shell, _, _, _| {
                    let core = core.clone();
                    let id = id.clone();
                    shell.bg.run(async move { core.start(Some(id)).await });
                })),
        );
    }
    card
}
