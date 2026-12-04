//! Domain lists: which sites go through the bypass.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, Window};

use super::{busy, field, new_input, set_text, text_of};
use crate::platform::lists::{self, ListSyncReport};
use crate::shell::{Background, Shell, Slot};
use crate::theme::{self, color};

/// The list the user edits most often: opened first.
const PREFERRED: &str = "list-general-user.txt";
/// Sites the program added on its own.
const AUTO_LIST: &str = "list-auto.txt";
/// Rows drawn at once; the search narrows a long list down.
const SHOWN: usize = 300;

pub struct State {
    files: Vec<String>,
    load_files: Slot<Result<Vec<String>, String>>,
    selected: Option<String>,
    domains: Vec<String>,
    load_domains: Slot<Result<Vec<String>, String>>,
    change: Slot<Result<Vec<String>, String>>,
    flush: Slot<Result<String, String>>,
    sync: Slot<Result<ListSyncReport, String>>,
    new_domain: Entity<InputState>,
    filter: Entity<InputState>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let new_domain = new_input("instagram.com или rutracker.org", window, cx);
        let filter = new_input("Поиск по списку", window, cx);
        // Redraw while the search text changes.
        cx.subscribe(&filter, |_: &mut Shell, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            files: Vec::new(),
            load_files: Slot::default(),
            selected: None,
            domains: Vec::new(),
            load_domains: Slot::default(),
            change: Slot::default(),
            flush: Slot::default(),
            sync: Slot::default(),
            new_domain,
            filter,
        }
    }

    pub fn load(&mut self, bg: &Background) {
        self.load_files.run_blocking(bg, lists::list_domain_files);
        if let Some(file) = self.selected.clone() {
            self.open(bg, file);
        }
    }

    fn open(&mut self, bg: &Background, file: String) {
        self.selected = Some(file.clone());
        self.domains.clear();
        self.load_domains
            .run_blocking(bg, move || lists::read_domains(&file));
    }
}

fn poll(shell: &mut Shell) {
    if let Some(result) = shell.lists.load_files.take() {
        match result {
            Ok(files) => {
                if shell.lists.selected.is_none() {
                    let first = files
                        .iter()
                        .find(|f| f.as_str() == PREFERRED)
                        .or_else(|| files.first())
                        .cloned();
                    if let Some(first) = first {
                        let bg = shell.bg.clone();
                        shell.lists.open(&bg, first);
                    }
                }
                shell.lists.files = files;
            }
            Err(error) => shell.err(format!("Не удалось загрузить списки: {error}")),
        }
    }
    if let Some(result) = shell.lists.load_domains.take() {
        match result {
            Ok(domains) => shell.lists.domains = domains,
            Err(error) => shell.err(error),
        }
    }
    if let Some(result) = shell.lists.change.take() {
        match result {
            Ok(domains) => {
                shell.lists.domains = domains;
                shell.ok("Список обновлён. Новые сайты заработают после перезапуска обхода.");
            }
            Err(error) => shell.err(error),
        }
    }
    if let Some(result) = shell.lists.flush.take() {
        match result {
            Ok(_) => shell.ok("Кэш DNS очищен"),
            Err(error) => shell.err(error),
        }
    }
    if let Some(result) = shell.lists.sync.take() {
        match result {
            Ok(report) => {
                shell.ok(format!("Списки обновлены: файлов {}", report.files_updated));
                let bg = shell.bg.clone();
                shell.lists.load(&bg);
            }
            Err(error) => shell.err(format!("Не удалось обновить списки: {error}")),
        }
    }
}

pub fn render(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    poll(shell);
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(tools_card(shell, cx))
        .child(list_card(shell, window, cx))
}

fn tools_card(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement {
    let state = &shell.lists;
    let sync = if state.sync.busy() {
        busy("Обновляем списки…").into_any_element()
    } else if shell.preview {
        theme::disabled_button("Обновить списки").into_any_element()
    } else {
        theme::primary_button("Обновить списки")
            .id("lists-sync")
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.lists.sync.run(&shell.bg, async {
                    let report = lists::update_remote_lists().await?;
                    if let Ok(dir) = lists::get_lists_dir() {
                        let bundle = crate::platform::process::resolve_binaries()
                            .map(|b| b.bin_dir.join("lists"))
                            .unwrap_or_default();
                        let _ = crate::engine::supervisor::cleanup_auto_hostlist(&dir, &bundle);
                    }
                    Ok(report)
                });
                cx.notify();
            }))
            .into_any_element()
    };
    theme::card().child(theme::setting_row(
        "Списки сайтов",
        "Через обход идут только сайты из этих списков. Готовые списки обновляются с GitHub, свои сайты добавляйте в list-general-user.txt.",
        div()
            .flex()
            .gap_2()
            .child(sync)
            .child(
                theme::button("Сбросить кэш DNS")
                    .id("lists-flush")
                    .on_click(cx.listener(|shell, _, _, _| {
                        shell
                            .lists
                            .flush
                            .run_blocking(&shell.bg, lists::flush_dns_cache);
                    })),
            )
            .child(
                theme::button("Открыть папку")
                    .id("lists-folder")
                    .on_click(cx.listener(|shell, _, _, _| {
                        if let Err(error) = lists::open_lists_folder() {
                            shell.err(error);
                        }
                    })),
            ),
    ))
}

fn list_card(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    let _ = window;
    let state = &shell.lists;
    let mut card = theme::card();
    if state.files.is_empty() {
        return card.child(if state.load_files.busy() {
            busy("Читаем списки…").into_any_element()
        } else {
            theme::muted("Списки не найдены: рядом с программой нет папки lists.").into_any_element()
        });
    }

    let mut tabs = div().flex().flex_wrap().gap_2();
    for (index, file) in state.files.iter().enumerate() {
        let active = state.selected.as_deref() == Some(file.as_str());
        let name = file.clone();
        tabs = tabs.child(
            theme::segment(file.clone(), active)
                .id(("list-file", index))
                .when(!active, |tab| tab.bg(color(theme::RAISED)))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    let bg = shell.bg.clone();
                    shell.lists.open(&bg, name.clone());
                    cx.notify();
                })),
        );
    }
    card = card.child(tabs).child(theme::divider());

    let Some(file) = state.selected.clone() else {
        return card;
    };
    let auto = file == AUTO_LIST;
    let filter = text_of(&state.filter, cx).to_lowercase();
    let shown: Vec<&String> = state
        .domains
        .iter()
        .filter(|d| filter.is_empty() || d.to_lowercase().contains(&filter))
        .collect();

    card = card.child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(theme::title(file.clone(), 16.0))
            .child(theme::pill(format!("{} записей", state.domains.len()), theme::TEXT_2)),
    );
    if auto {
        card = card.child(theme::faint(
            "Сайты, которые программа добавила сама. Удаление сайта отсюда добавит его в исключения, чтобы он не попал сюда снова.",
        ));
    }

    let mut controls = div().flex().items_center().gap_2();
    if !auto {
        let target = file.clone();
        controls = controls.child(field(&state.new_domain, 280.0)).child(
            if state.change.busy() {
                theme::disabled_button("Добавить").into_any_element()
            } else {
                theme::primary_button("Добавить")
                    .id("lists-add")
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        let domain = text_of(&shell.lists.new_domain, cx);
                        if domain.is_empty() {
                            return;
                        }
                        set_text(&shell.lists.new_domain, "", window, cx);
                        let target = target.clone();
                        shell.lists.change.run_blocking(&shell.bg, move || {
                            lists::add_domain_to_list(&target, &domain)
                        });
                        cx.notify();
                    }))
                    .into_any_element()
            },
        );
    }
    controls = controls.child(div().flex_1()).child(field(&state.filter, 220.0));
    card = card.child(controls);

    if state.load_domains.busy() {
        return card.child(busy("Читаем список…"));
    }
    if shown.is_empty() {
        return card.child(theme::muted(if filter.is_empty() {
            "Список пуст."
        } else {
            "Ничего не найдено."
        }));
    }
    let mut rows = div().flex().flex_col();
    for (index, domain) in shown.iter().take(SHOWN).enumerate() {
        let target = file.clone();
        let removed = (*domain).clone();
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .h(px(32.0))
                .rounded(px(7.0))
                .when(index % 2 == 0, |row| row.bg(color(theme::RAISED)))
                .child(div().flex_1().min_w_0().child(theme::mono((*domain).clone())))
                .child(
                    theme::link("Убрать")
                        .id(("list-remove", index))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            let target = target.clone();
                            let domain = removed.clone();
                            shell.lists.change.run_blocking(&shell.bg, move || {
                                if target == AUTO_LIST {
                                    lists::remove_auto_domain(&domain)
                                } else {
                                    lists::remove_domain_from_list(&target, &domain)
                                }
                            });
                            cx.notify();
                        })),
                ),
        );
    }
    card = card.child(theme::scroll_box("list-domains", 440.0).child(rows));
    if shown.len() > SHOWN {
        card = card.child(theme::faint(format!(
            "Показаны первые {SHOWN} из {}. Уточните поиск, чтобы найти остальные.",
            shown.len()
        )));
    }
    card
}
