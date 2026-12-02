//! Per-app split: which programs go through the bypass and which go
//! direct. Works on winws2 strategies (zapret2 Lua presets, Ultimate and
//! generated configs) through winws2-split.exe.

use std::collections::{BTreeSet, HashMap};

use eframe::egui::{self, RichText, Vec2};

use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, GOOD, TEXT, TEXT_2, TEXT_3, WARN};
use crate::platform::app_split::{self, AppInfo};
use crate::platform::settings::AppSplitMode;

type Icon = Option<(usize, Vec<u8>)>;

#[derive(Default)]
pub struct AppsPage {
    /// Draft: applied explicitly because applying restarts the engine.
    draft: Option<Draft>,
    running: Vec<AppInfo>,
    load: Job<Vec<AppInfo>>,
    icons: HashMap<String, Option<egui::TextureHandle>>,
    icon_job: Job<Vec<(String, Icon)>>,
    filter: String,
    manual: String,
    show_system: bool,
}

#[derive(Clone, PartialEq)]
struct Draft {
    mode: AppSplitMode,
    apps: BTreeSet<String>,
}

impl AppsPage {
    pub fn on_enter(&mut self, shared: &mut Shared) {
        self.draft = None;
        self.refresh(shared);
    }

    fn refresh(&mut self, shared: &Shared) {
        if !self.load.busy() {
            self.load.run_blocking(&shared.rt, app_split::list_running_apps);
        }
    }

    /// Loads icons for paths that have none yet, in one background batch.
    fn request_icons(&mut self, shared: &Shared, paths: Vec<String>) {
        if self.icon_job.busy() {
            return;
        }
        let missing: Vec<String> = paths
            .into_iter()
            .filter(|p| !self.icons.contains_key(p))
            .take(60)
            .collect();
        if missing.is_empty() {
            return;
        }
        for path in &missing {
            self.icons.insert(path.clone(), None);
        }
        self.icon_job.run_blocking(&shared.rt, move || {
            missing
                .into_iter()
                .map(|path| {
                    let icon = crate::native::icons::exe_icon(&path);
                    (path, icon)
                })
                .collect()
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(apps) = self.load.take() {
            self.running = apps;
        }
        if let Some(icons) = self.icon_job.take() {
            for (path, icon) in icons {
                let texture = icon.map(|(size, rgba)| {
                    ctx.load_texture(
                        format!("icon:{path}"),
                        egui::ColorImage::from_rgba_unmultiplied([size, size], &rgba),
                        egui::TextureOptions::LINEAR,
                    )
                });
                self.icons.insert(path, texture);
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        self.poll(ui.ctx());
        if self.running.is_empty() && !self.load.busy() && self.draft.is_none() {
            self.refresh(shared);
        }
        let saved = Draft {
            mode: shared.settings.app_split_mode,
            apps: shared.settings.app_split_list.iter().cloned().collect(),
        };
        let mut draft = self.draft.clone().unwrap_or_else(|| saved.clone());

        self.mode_card(ui, shared, &mut draft);
        ui.add_space(12.0);
        self.lists(ui, shared, &mut draft);
        ui.add_space(12.0);

        let dirty = draft != saved;
        self.draft = dirty.then_some(draft.clone());
        if dirty {
            self.apply_bar(ui, shared, &draft);
        }
    }

    fn mode_card(&mut self, ui: &mut egui::Ui, shared: &mut Shared, draft: &mut Draft) {
        theme::card(ui, |ui| {
            theme::header(
                ui,
                "Какие программы идут через обход",
                Some("Разделение работает на стратегиях zapret2 (Lua-пресеты, Ultimate и созданные конфиги) через winws2-split. На стратегиях zapret1 (Flowseal) обход применяется ко всем программам."),
                |_| {},
            );
            ui.columns(3, |cols| {
                for (col, (mode, title, text)) in cols.iter_mut().zip([
                    (AppSplitMode::Disabled, "Все программы", "Обход для всех приложений, как обычно."),
                    (AppSplitMode::Allowlist, "Только выбранные", "Через обход идут только отмеченные программы, остальные напрямую."),
                    (AppSplitMode::Blocklist, "Кроме выбранных", "Отмеченные программы идут напрямую, остальные через обход."),
                ]) {
                    if mode_tile(col, draft.mode == mode, title, text) {
                        draft.mode = mode;
                    }
                }
            });
            if let Some(status) = shared.snap.link.status() {
                let note = match status.app_split_not_enforced_reason.as_deref() {
                    _ if status.app_split_enforced => Some(("Разделение сейчас работает".to_owned(), GOOD)),
                    Some("flowseal") if draft.mode != AppSplitMode::Disabled => Some((
                        "Сейчас активна стратегия zapret1 (Flowseal): разделение на неё не действует.".to_owned(),
                        WARN,
                    )),
                    Some("binary_missing") if draft.mode != AppSplitMode::Disabled => Some((
                        "Движок разделения winws2-split.exe не найден, обход работает без разделения.".to_owned(),
                        WARN,
                    )),
                    _ => None,
                };
                if let Some((text, color)) = note {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        theme::dot(ui, color);
                        ui.label(RichText::new(text).color(color).size(13.0));
                    });
                }
            }
        });
    }

    fn lists(&mut self, ui: &mut egui::Ui, shared: &mut Shared, draft: &mut Draft) {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_owned()).to_lowercase();
        let filter = self.filter.trim().to_lowercase();

        // Selected programs first, then the running ones not yet selected.
        let selected: Vec<String> = draft.apps.iter().cloned().collect();
        let running: Vec<(String, String)> = self
            .running
            .iter()
            .map(|a| (a.name.clone(), app_split::normalize_app_path(&a.path)))
            .filter(|(_, path)| !draft.apps.contains(path))
            // Screenshots for the README must not show the user's own programs.
            .filter(|(_, path)| {
                if shared.screenshot_mode {
                    path.starts_with(&windir)
                } else {
                    self.show_system || !path.starts_with(&windir)
                }
            })
            .filter(|(name, path)| filter.is_empty() || name.to_lowercase().contains(&filter) || path.contains(&filter))
            .collect();
        let mut want_icons: Vec<String> = selected.clone();
        want_icons.extend(running.iter().map(|(_, p)| p.clone()));
        self.request_icons(shared, want_icons);

        let height = (ui.ctx().content_rect().height() - 420.0).max(260.0);
        ui.columns(2, |cols| {
            theme::card(&mut cols[0], |ui| {
                ui.set_min_height(height);
                let title = match draft.mode {
                    AppSplitMode::Allowlist => "Через обход",
                    AppSplitMode::Blocklist => "Напрямую, без обхода",
                    AppSplitMode::Disabled => "Выбранные программы",
                };
                ui.horizontal(|ui| {
                    ui.label(theme::title(title, 15.0));
                    theme::pill(ui, &theme::plural(selected.len(), "программа", "программы", "программ"), TEXT_2);
                });
                ui.add_space(4.0);
                if draft.mode == AppSplitMode::Disabled && !selected.is_empty() {
                    ui.label(RichText::new("Список не действует, пока выбран режим «Все программы».").color(TEXT_3).size(12.5));
                }
                if selected.is_empty() {
                    theme::paragraph(ui, "Пока пусто. Отметьте программы справа или добавьте exe по пути ниже.");
                    if draft.mode == AppSplitMode::Allowlist {
                        ui.label(RichText::new("В режиме «Только выбранные» без программ весь трафик пойдёт напрямую.").color(WARN).size(13.0));
                    }
                }
                let mut remove = None;
                egui::ScrollArea::vertical()
                    .id_salt("apps-selected")
                    .max_height(height - 110.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for path in &selected {
                            if app_row(ui, &self.icons, &file_name(path), path, true) {
                                remove = Some(path.clone());
                            }
                        }
                    });
                if let Some(path) = remove {
                    draft.apps.remove(&path);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    theme::input(ui, &mut self.manual, r"C:\Program Files\App\app.exe", (ui.available_width() - 110.0).max(140.0));
                    let path = self.manual.trim().trim_matches('"').to_owned();
                    let valid = path.to_lowercase().ends_with(".exe");
                    if theme::button_enabled(ui, valid, "Добавить").clicked() {
                        draft.apps.insert(app_split::normalize_app_path(&path));
                        self.manual.clear();
                    }
                });
            });

            theme::card(&mut cols[1], |ui| {
                ui.set_min_height(height);
                ui.horizontal(|ui| {
                    ui.label(theme::title("Запущенные программы", 15.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button_enabled(ui, !self.load.busy(), "Обновить").clicked() {
                            self.refresh(shared);
                        }
                        if self.load.busy() {
                            ui.add(egui::Spinner::new().size(14.0));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    theme::input(ui, &mut self.filter, "Поиск", 180.0);
                    theme::check(ui, &mut self.show_system, RichText::new("Системные").size(13.0));
                });
                ui.add_space(4.0);
                let mut add = None;
                egui::ScrollArea::vertical()
                    .id_salt("apps-running")
                    .max_height(height - 90.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if running.is_empty() {
                            ui.label(theme::muted("Ничего не найдено. Запустите нужную программу и нажмите «Обновить».").size(13.0));
                        }
                        for (name, path) in &running {
                            if app_row(ui, &self.icons, name, path, false) {
                                add = Some(path.clone());
                            }
                        }
                    });
                if let Some(path) = add {
                    draft.apps.insert(path);
                }
            });
        });
        ui.add_space(6.0);
        ui.label(theme::faint("Внутри одного браузера разделить вкладки нельзя: это один exe. Лаунчеры и их помощники — отдельные exe, отмечать нужно каждый. UWP-приложения и IPv6 пока не поддерживаются."));
    }

    fn apply_bar(&mut self, ui: &mut egui::Ui, shared: &mut Shared, draft: &Draft) {
        theme::banner(ui, theme::accent(ui), |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::strong("Есть несохранённые изменения"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary(ui, "Применить").clicked() {
                        let mode = draft.mode;
                        let apps: Vec<String> = draft.apps.iter().take(100).cloned().collect();
                        if shared.update_settings(|s| {
                            s.app_split_mode = mode;
                            s.app_split_list = apps;
                        }) {
                            shared.ok("Разделение по приложениям сохранено");
                            shared.restart_for_setting();
                            self.draft = None;
                        }
                    }
                    if theme::button(ui, "Отменить").clicked() {
                        self.draft = None;
                    }
                });
            });
            if shared.snap.link.running() {
                ui.label(theme::faint("Применение кратко перезапустит обход."));
            }
        });
    }
}

fn mode_tile(ui: &mut egui::Ui, active: bool, title: &str, text: &str) -> bool {
    let accent = theme::accent(ui);
    let response = egui::Frame::new()
        .fill(if active { theme::wash(accent, 0.14) } else { theme::RAISED })
        .stroke(egui::Stroke::new(1.0_f32, if active { theme::wash(accent, 0.7) } else { theme::BORDER }))
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(68.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.label(theme::strong(title).size(14.0).color(if active { accent } else { TEXT }));
                ui.add(egui::Label::new(theme::muted(text).size(12.5)).wrap());
            });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.clicked() && !active
}

/// One program row with its icon. Returns true when the action was clicked.
fn app_row(
    ui: &mut egui::Ui,
    icons: &HashMap<String, Option<egui::TextureHandle>>,
    name: &str,
    path: &str,
    selected: bool,
) -> bool {
    let mut clicked = false;
    let response = egui::Frame::new()
        .corner_radius(7)
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                match icons.get(path).and_then(Option::as_ref) {
                    Some(texture) => {
                        ui.add(egui::Image::new((texture.id(), Vec2::splat(24.0))));
                    }
                    None => {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect.shrink(2.0), 5, theme::HOVER);
                        let letter = name.chars().next().unwrap_or('?').to_uppercase().to_string();
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            letter,
                            egui::FontId::proportional(12.0),
                            TEXT_2,
                        );
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.set_width((ui.available_width() - 90.0).max(80.0));
                    ui.add(egui::Label::new(RichText::new(name).size(13.5).color(TEXT)).truncate());
                    ui.add(egui::Label::new(RichText::new(path).size(11.0).color(TEXT_3)).truncate());
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if selected { "Убрать" } else { "Добавить" };
                    clicked = theme::link(ui, label).clicked();
                });
            });
        })
        .response;
    if response.hovered() {
        ui.painter().rect_filled(response.rect, 7, egui::Color32::from_white_alpha(6));
    }
    clicked
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}
