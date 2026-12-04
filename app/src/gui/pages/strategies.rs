//! Installed strategies: pick one and switch the bypass to it.

use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, FontWeight};

use crate::backend::Snapshot;
use crate::engine::flowseal2::{self, SourceInfo, UpdateReport, YoutubeWs};
use crate::platform::process::LuaStrategy;
use crate::shell::{Page, Shell, Slot};
use crate::theme::{self, color};

/// Groups in display order with their captions.
const FAMILIES: [(&str, fn(&LuaStrategy) -> bool); 5] = [
    ("zapret2", |s| {
        s.category != "custom"
            && s.category != "flowseal"
            && s.category != "flowseal2"
            && !s.id.starts_with("kinlay0-")
    }),
    ("Flowseal", |s| s.category == "flowseal2"),
    ("kinlay0", |s| s.category != "custom" && s.id.starts_with("kinlay0-")),
    ("zapret1 · Flowseal", |s| s.category == "flowseal"),
    ("Свои конфиги", |s| s.category == "custom"),
];

/// Index of the Flowseal tab in FAMILIES.
const FLOWSEAL_TAB: usize = 1;

#[derive(Default)]
pub struct State {
    update: Slot<Result<UpdateReport, String>>,
    reset: Slot<Result<(), String>>,
    info: Option<SourceInfo>,
    last: Option<UpdateReport>,
}

/// The Flowseal tab header: where the strategies come from, the GitHub
/// update and the YouTube WS mode of the collection.
fn flowseal_card(shell: &mut Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    if let Some(result) = shell.strategies_page.update.take() {
        match result {
            Ok(report) => {
                shell.ok(format!(
                    "Стратегии Flowseal {} загружены: {} шт.{}",
                    report.version,
                    report.strategies,
                    if report.rejected.is_empty() {
                        String::new()
                    } else {
                        format!(", не подошли: {}", report.rejected.len())
                    }
                ));
                shell.strategies_page.last = Some(report);
            }
            Err(e) => shell.err(format!("Не удалось обновить стратегии Flowseal: {e}")),
        }
        shell.strategies_page.info = None;
        shell.reload_strategies();
    }
    if let Some(result) = shell.strategies_page.reset.take() {
        match result {
            Ok(()) => shell.ok("Возвращены встроенные стратегии Flowseal"),
            Err(e) => shell.err(format!("Не удалось удалить скачанные стратегии: {e}")),
        }
        shell.strategies_page.info = None;
        shell.strategies_page.last = None;
        shell.reload_strategies();
    }
    let info = shell
        .strategies_page
        .info
        .get_or_insert_with(flowseal2::source_info)
        .clone();

    let source = match &info.downloaded {
        Some(meta) => format!(
            "Скачано с GitHub: {} ({}), {} файлов. Встроенная копия — {}.",
            meta.version,
            if meta.source == "main" { "ветка main" } else { "релиз" },
            meta.files,
            info.bundled_version
        ),
        None => format!("Встроенная копия {} из репозитория {}.", info.bundled_version, flowseal2::REPO),
    };
    let mut hint = format!(
        "Сборник Flowseal для zapret2: {} стратегий. {source}",
        info.total
    );
    if info.broken > 0 {
        hint.push_str(&format!(" Не запустятся: {}.", info.broken));
    }

    let busy = shell.strategies_page.update.busy() || shell.strategies_page.reset.busy();
    let mut buttons = div().flex().gap_2().flex_wrap();
    if busy {
        buttons = buttons.child(super::busy("Загрузка с GitHub…"));
    } else {
        buttons = buttons
            .child(
                theme::primary_button("Обновить с GitHub")
                    .id("fs2-update")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell
                            .strategies_page
                            .update
                            .run(&shell.bg, flowseal2::update_from_github(false));
                        cx.notify();
                    })),
            )
            .child(
                theme::button("Из ветки main")
                    .id("fs2-update-main")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell
                            .strategies_page
                            .update
                            .run(&shell.bg, flowseal2::update_from_github(true));
                        cx.notify();
                    })),
            );
        if info.downloaded.is_some() {
            buttons = buttons.child(
                theme::button("Вернуть встроенные")
                    .id("fs2-reset")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell
                            .strategies_page
                            .reset
                            .run_blocking(&shell.bg, flowseal2::reset_download);
                        cx.notify();
                    })),
            );
        }
    }

    let current = YoutubeWs::from_setting(&shell.settings.flowseal_youtube_ws);
    let mut modes = theme::segments();
    for mode in YoutubeWs::ALL {
        modes = modes.child(
            theme::segment(mode.label(), mode == current)
                .id(gpui_kit::SharedString::from(format!("fs2-ws-{}", mode.setting())))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.update_settings(|s| s.flowseal_youtube_ws = mode.setting().to_owned());
                    cx.notify();
                })),
        );
    }

    let mut card = theme::card()
        .flex()
        .flex_col()
        .gap_3()
        .child(theme::header("Flowseal · zapret-discord-youtube", Some(hint.into()), None))
        .child(buttons)
        .child(theme::divider())
        .child(theme::setting_row(
            "YouTube WS",
            "Отдельный профиль для видеосерверов googlevideo.com с уменьшенным окном TCP, как пункт 7 в service.bat. Применяется при следующем включении стратегии Flowseal.",
            modes,
        ))
        .child(theme::faint(
            "Игровой фильтр Flowseal включается режимом «Игровой» в настройках обхода (порты оттуда же).",
        ));
    if let Some(report) = &shell.strategies_page.last {
        for (file, reason) in report.rejected.iter().take(6) {
            card = card.child(theme::faint(format!("{file}: {reason}")));
        }
    }
    card
}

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
    let tab = super::tab_of(shell).min(FAMILIES.len() - 1);
    if tab == FLOWSEAL_TAB {
        page = page.child(flowseal_card(shell, cx));
    }
    let (_, belongs) = FAMILIES[tab];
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
