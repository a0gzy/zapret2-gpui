use eframe::egui::{self, RichText};

use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, TEXT, TEXT_2};
use crate::platform::lists::{self, ListSyncReport};

const AUTO_LIST: &str = "list-auto.txt";
const PREFERRED: &str = "list-general-user.txt";

#[derive(Default)]
pub struct ListsPage {
    files: Vec<String>,
    selected: Option<String>,
    domains: Vec<String>,
    new_domain: String,
    filter: String,
    load_files: Job<Result<Vec<String>, String>>,
    load_domains: Job<Result<Vec<String>, String>>,
    change: Job<Result<Vec<String>, String>>,
    flush: Job<Result<String, String>>,
    sync: Job<Result<ListSyncReport, String>>,
    sync_report: Option<ListSyncReport>,
}

impl ListsPage {
    pub fn on_enter(&mut self, shared: &mut Shared) {
        self.load_files.run_blocking(&shared.rt, lists::list_domain_files);
        if let Some(file) = self.selected.clone() {
            self.open(shared, file);
        }
    }

    fn open(&mut self, shared: &Shared, file: String) {
        self.selected = Some(file.clone());
        self.domains.clear();
        self.load_domains
            .run_blocking(&shared.rt, move || lists::read_domains(&file));
    }

    fn poll(&mut self, shared: &mut Shared) {
        if let Some(result) = self.load_files.take() {
            match result {
                Ok(files) => {
                    if self.selected.is_none() {
                        let first = files
                            .iter()
                            .find(|f| f.as_str() == PREFERRED)
                            .or_else(|| files.first())
                            .cloned();
                        if let Some(file) = first {
                            self.open(shared, file);
                        }
                    }
                    self.files = files;
                }
                Err(error) => shared.err(format!("Не удалось загрузить списки: {error}")),
            }
        }
        if let Some(result) = self.load_domains.take() {
            match result {
                Ok(domains) => self.domains = domains,
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.change.take() {
            match result {
                Ok(domains) => {
                    self.domains = domains;
                    shared.ok("Список обновлён. Новые сайты заработают после перезапуска обхода.");
                }
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.flush.take() {
            match result {
                Ok(_) => shared.ok("Кэш DNS очищен"),
                Err(error) => shared.err(error),
            }
        }
        if let Some(result) = self.sync.take() {
            match result {
                Ok(report) => {
                    shared.ok(format!("Списки обновлены: файлов {}", report.files_updated));
                    self.sync_report = Some(report);
                    self.on_enter(shared);
                }
                Err(error) => shared.err(format!("Не удалось обновить списки: {error}")),
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        self.poll(shared);

        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 420.0).max(240.0));
                    ui.label(theme::title("Какие сайты идут через обход", 16.0));
                    theme::paragraph(
                        ui,
                        "Стратегии применяют обход к доменам из этих файлов. Добавьте сайт, который не открывается, а потом перезапустите обход.",
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::button(ui, "Открыть папку").clicked() {
                        if let Err(error) = lists::open_lists_folder() {
                            shared.err(error);
                        }
                    }
                    if theme::button_enabled(ui, !self.flush.busy(), "Сбросить кэш DNS")
                        .on_hover_text("ipconfig /flushdns")
                        .clicked()
                    {
                        self.flush.run_blocking(&shared.rt, lists::flush_dns_cache);
                    }
                    let syncing = self.sync.busy();
                    if theme::primary_enabled(ui, !syncing, if syncing { "Обновляем…" } else { "Обновить списки" })
                        .on_hover_text("Скачать актуальные списки заблокированных ресурсов с GitHub Flowseal")
                        .clicked()
                    {
                        self.sync.run(&shared.rt, async {
                            let report = lists::update_remote_lists().await?;
                            if let Ok(dir) = lists::get_lists_dir() {
                                let bundle = crate::platform::process::resolve_binaries()
                                    .map(|b| b.bin_dir.join("lists"))
                                    .unwrap_or_default();
                                let _ = crate::engine::supervisor::cleanup_auto_hostlist(&dir, &bundle);
                            }
                            Ok(report)
                        });
                    }
                });
            });
            if let Some(report) = &self.sync_report {
                ui.label(theme::faint(&report.message));
            }
        });
        ui.add_space(12.0);

        let height = (ui.ctx().content_rect().height() - 300.0).max(380.0);
        ui.horizontal_top(|ui| {
            let left_width = 230.0;
            ui.allocate_ui_with_layout(
                egui::vec2(left_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                theme::card(ui, |ui| {
                    ui.set_min_height(height - 40.0);
                    ui.label(theme::caps("Файлы"));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("list-files")
                        .max_height(height - 70.0)
                        .show(ui, |ui| {
                            if self.load_files.busy() && self.files.is_empty() {
                                theme::busy(ui, "Загрузка…");
                            }
                            let mut open = None;
                            for file in &self.files {
                                let active = self.selected.as_deref() == Some(file.as_str());
                                let label = if file == AUTO_LIST {
                                    format!("{file}  · авто")
                                } else {
                                    file.clone()
                                };
                                let text = if active {
                                    theme::strong(label).size(13.5)
                                } else {
                                    RichText::new(label).size(13.5).color(TEXT_2)
                                };
                                let button = egui::Button::selectable(active, text)
                                    .min_size(egui::vec2(ui.available_width(), 28.0));
                                if ui.add(button).clicked() && !active {
                                    open = Some(file.clone());
                                }
                            }
                            if let Some(file) = open {
                                self.filter.clear();
                                self.open(shared, file);
                            }
                        });
                });
            });

            ui.vertical(|ui| {
                theme::card(ui, |ui| {
                    ui.set_min_height(height - 40.0);
                    let Some(file) = self.selected.clone() else {
                        ui.label(theme::muted("Выберите файл слева."));
                        return;
                    };
                    let auto = file == AUTO_LIST;
                    ui.horizontal(|ui| {
                        ui.label(theme::title(&file, 16.0));
                        theme::pill(ui, &theme::plural(self.domains.len(), "запись", "записи", "записей"), TEXT_2);
                    });
                    if auto {
                        theme::paragraph(
                            ui,
                            "Сайты, которые программа добавила сама. Удаление сайта отсюда добавит его в исключения, чтобы он не попал сюда снова.",
                        );
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if !auto {
                            let response = theme::input(ui, &mut self.new_domain, "instagram.com или rutracker.org", 260.0);
                            let submit = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let can = !self.new_domain.trim().is_empty() && !self.change.busy();
                            if (theme::primary_enabled(ui, can, "Добавить").clicked() || submit) && can {
                                let domain = self.new_domain.trim().to_owned();
                                let target = file.clone();
                                self.new_domain.clear();
                                self.change.run_blocking(&shared.rt, move || {
                                    lists::add_domain_to_list(&target, &domain)
                                });
                            }
                            ui.add_space(12.0);
                        }
                        theme::input(ui, &mut self.filter, "Поиск по списку", 200.0);
                    });
                    ui.add_space(6.0);

                    if self.load_domains.busy() {
                        theme::busy(ui, "Загрузка доменов…");
                        return;
                    }
                    let filter = self.filter.trim().to_lowercase();
                    let shown: Vec<&String> = self
                        .domains
                        .iter()
                        .filter(|d| filter.is_empty() || d.to_lowercase().contains(&filter))
                        .collect();
                    if shown.is_empty() {
                        ui.label(theme::muted(if self.domains.is_empty() {
                            "Список пуст."
                        } else {
                            "Ничего не найдено."
                        }));
                        return;
                    }
                    let row_height = 28.0;
                    let mut remove = None;
                    egui::ScrollArea::vertical()
                        .id_salt(("domains", &file))
                        .max_height(height - 150.0)
                        .auto_shrink([false, true])
                        .show_rows(ui, row_height, shown.len(), |ui, range| {
                            for domain in &shown[range] {
                                ui.horizontal(|ui| {
                                    ui.set_height(row_height - 4.0);
                                    ui.label(RichText::new(domain.as_str()).color(TEXT).size(13.5));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let tip = if auto { "Убрать и не добавлять снова" } else { "Удалить из списка" };
                                        if ui
                                            .add_enabled(
                                                !self.change.busy(),
                                                egui::Button::new(RichText::new("Удалить").size(12.5).color(theme::TEXT_3)).frame(false),
                                            )
                                            .on_hover_text(tip)
                                            .clicked()
                                        {
                                            remove = Some((*domain).clone());
                                        }
                                    });
                                });
                            }
                        });
                    if let Some(domain) = remove {
                        let target = file.clone();
                        self.change.run_blocking(&shared.rt, move || {
                            if target == AUTO_LIST {
                                lists::remove_auto_domain(&domain)
                            } else {
                                lists::remove_domain_from_list(&target, &domain)
                            }
                        });
                    }
                });
            });
        });
        ui.label(theme::faint(
            "После добавления сайта очистите кэш DNS или перезапустите браузер.",
        ));
    }
}
