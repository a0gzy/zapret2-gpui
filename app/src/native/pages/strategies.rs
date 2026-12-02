use eframe::egui::{self, RichText, Vec2};

use crate::engine::SupervisorState;
use crate::native::app::Shared;
use crate::native::theme::{self, GOOD, TEXT_2, TEXT_3};
use crate::platform::process::LuaStrategy;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    All,
    Flowseal,
    Zapret2,
    Kinlay0,
    Custom,
}

impl Family {
    fn of(strategy: &LuaStrategy) -> Family {
        if strategy.category == "custom" {
            Family::Custom
        } else if strategy.id.starts_with("kinlay0-") {
            Family::Kinlay0
        } else if strategy.category == "flowseal" {
            Family::Flowseal
        } else {
            Family::Zapret2
        }
    }

    fn label(self) -> &'static str {
        match self {
            Family::All => "Все",
            Family::Flowseal => "zapret1 · Flowseal",
            Family::Zapret2 => "zapret2",
            Family::Kinlay0 => "kinlay0",
            Family::Custom => "Свои",
        }
    }
}

pub struct StrategiesPage {
    query: String,
    family: Family,
    editor: Option<Editor>,
    confirm_delete: Option<String>,
}

impl Default for StrategiesPage {
    fn default() -> Self {
        Self {
            query: String::new(),
            family: Family::All,
            editor: None,
            confirm_delete: None,
        }
    }
}

struct Editor {
    id: Option<String>,
    name: String,
    description: String,
    engine: &'static str,
    args: String,
    parsed: Vec<String>,
    error: Option<String>,
}

impl StrategiesPage {
    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        ui.horizontal(|ui| {
            theme::input(ui, &mut self.query, "Поиск по названию или описанию", 280.0);
            let options = [
                Family::All,
                Family::Flowseal,
                Family::Zapret2,
                Family::Kinlay0,
                Family::Custom,
            ]
            .map(|f| (f, f.label()));
            if let Some(family) = theme::segmented(ui, self.family, &options) {
                self.family = family;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::button(ui, "Свой конфиг").clicked() {
                    self.editor = Some(Editor::new(None));
                }
            });
        });
        ui.add_space(4.0);
        theme::paragraph(
            ui,
            "Не знаете, что выбрать? На главной нажмите «Подобрать автоматически» — программа сама найдёт рабочую стратегию.",
        );
        ui.add_space(8.0);

        let link = shared.snap.link.clone();
        let running_id = link
            .status()
            .filter(|s| matches!(s.state, SupervisorState::Running | SupervisorState::Starting))
            .and_then(|s| s.active_strategy.clone());
        let selected_id = shared.settings.last_strategy_id.clone();
        let query = self.query.trim().to_lowercase();
        let busy = shared.rt.core.probe_cycle_running()
            || matches!(link.state(), SupervisorState::Starting | SupervisorState::Stopping);

        let list: Vec<LuaStrategy> = shared
            .strategies
            .iter()
            .filter(|s| self.family == Family::All || Family::of(s) == self.family)
            .filter(|s| {
                query.is_empty()
                    || s.name.to_lowercase().contains(&query)
                    || s.description.to_lowercase().contains(&query)
                    || s.id.contains(&query)
            })
            .cloned()
            .collect();

        if list.is_empty() {
            theme::card(ui, |ui| {
                ui.label(theme::muted(if self.family == Family::Custom && query.is_empty() {
                    "Своих конфигов пока нет. Нажмите «Свой конфиг», чтобы вставить строку запуска из .bat файла."
                } else {
                    "Подходящих стратегий нет."
                }));
            });
        }

        for strategy in &list {
            let running = running_id.as_deref() == Some(strategy.id.as_str());
            let selected = !running && selected_id.as_deref() == Some(strategy.id.as_str());
            self.row(ui, shared, strategy, running, selected, running_id.is_some(), busy);
            ui.add_space(6.0);
        }

        self.editor_window(ui.ctx(), shared);
        self.delete_window(ui.ctx(), shared);
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        shared: &mut Shared,
        strategy: &LuaStrategy,
        running: bool,
        selected: bool,
        engine_on: bool,
        busy: bool,
    ) {
        let accent = theme::accent(ui);
        let frame = egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(
                1.0_f32,
                if running { theme::wash(GOOD, 0.6) } else { theme::BORDER },
            ))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(16, 12));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 230.0).max(200.0));
                    ui.horizontal(|ui| {
                        ui.label(theme::strong(&strategy.name).size(15.0));
                        let family = Family::of(strategy);
                        theme::pill(ui, family.label(), TEXT_2);
                        if strategy.engine == "winws2" && family != Family::Zapret2 && family != Family::Kinlay0 {
                            theme::pill(ui, "winws2", TEXT_3);
                        }
                        if running {
                            theme::pill(ui, "РАБОТАЕТ", GOOD);
                        } else if selected {
                            theme::pill(ui, "ВЫБРАНА", accent);
                        }
                    });
                    if !strategy.description.is_empty() {
                        ui.add(egui::Label::new(theme::muted(&strategy.description).size(13.0)).wrap());
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if running {
                        if theme::button_enabled(ui, !busy, "Выключить").clicked() {
                            shared.stop();
                        }
                    } else {
                        let text = if engine_on { "Переключить" } else { "Включить" };
                        if theme::primary_enabled(ui, !busy, text).clicked() {
                            shared.start(Some(strategy.id.clone()));
                            shared.reload_settings();
                        }
                    }
                    if strategy.category == "custom" {
                        if theme::link(ui, "Удалить").clicked() {
                            self.confirm_delete = Some(strategy.id.clone());
                        }
                        if theme::link(ui, "Изменить").clicked() {
                            self.editor = Some(Editor::new(Some(strategy)));
                        }
                    }
                });
            });
        });
    }

    fn delete_window(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let Some(id) = self.confirm_delete.clone() else {
            return;
        };
        let name = shared.strategy_name(&id);
        let modal = theme::modal("delete-profile").show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(theme::title("Удалить конфиг?", 17.0));
            ui.add_space(4.0);
            theme::paragraph(ui, format!("Конфиг «{name}» будет удалён без возможности восстановления."));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if theme::danger(ui, true, "Удалить").clicked() {
                    match crate::platform::custom_profiles::delete_custom_profile(&id) {
                        Ok(()) => {
                            shared.ok("Конфиг удалён");
                            shared.reload_strategies();
                        }
                        Err(error) => shared.err(error),
                    }
                    self.confirm_delete = None;
                }
                if theme::button(ui, "Отмена").clicked() {
                    self.confirm_delete = None;
                }
            });
        });
        if modal.should_close() {
            self.confirm_delete = None;
        }
    }

    fn editor_window(&mut self, ctx: &egui::Context, shared: &mut Shared) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut close = false;
        let modal = theme::modal("profile-editor").show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(theme::title(
                if editor.id.is_some() { "Изменить конфиг" } else { "Свой конфиг" },
                18.0,
            ));
            theme::paragraph(
                ui,
                "Вставьте аргументы или целую строку из .bat файла. Префиксы start и winws.exe, а также %BIN% и %LISTS% подставятся сами.",
            );
            ui.add_space(8.0);
            ui.label(theme::strong("Название").size(13.0));
            theme::input(ui, &mut editor.name, "Например: Мой конфиг для провайдера", f32::INFINITY);
            ui.label(theme::strong("Описание").size(13.0));
            theme::input(ui, &mut editor.description, "Для чего этот конфиг", f32::INFINITY);
            ui.label(theme::strong("Движок").size(13.0));
            if let Some(engine) = theme::segmented(
                ui,
                editor.engine,
                &[("winws", "winws (Flowseal, v1)"), ("winws2", "winws2 (zapret2, Lua)")],
            ) {
                editor.engine = engine;
            }
            ui.label(theme::strong("Параметры запуска").size(13.0));
            let changed = ui
                .add(
                    egui::TextEdit::multiline(&mut editor.args)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(5)
                        .desired_width(f32::INFINITY)
                        .hint_text("--wf-tcp=80,443 --filter-tcp=443 --hostlist=\"%LISTS%youtube.txt\" --dpi-desync=fake"),
                )
                .changed();
            if changed {
                editor.parsed.clear();
            }
            if !editor.parsed.is_empty() {
                ui.label(theme::faint(format!("Распознано аргументов: {}", editor.parsed.len())));
                egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for token in &editor.parsed {
                            theme::tile(ui, |ui| {
                                ui.label(RichText::new(token).monospace().size(12.0));
                            });
                        }
                    });
                });
            }
            if let Some(error) = &editor.error {
                ui.label(RichText::new(error).color(theme::BAD));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let can_save = !editor.name.trim().is_empty() && !editor.args.trim().is_empty();
                if theme::primary_enabled(ui, can_save, "Сохранить").clicked() {
                    match editor.save() {
                        Ok(()) => {
                            shared.ok("Конфиг сохранён");
                            shared.reload_strategies();
                            close = true;
                        }
                        Err(error) => editor.error = Some(error),
                    }
                }
                if theme::button(ui, "Проверить разбор").clicked() {
                    match parse_args(&editor.args) {
                        Ok(tokens) => {
                            editor.parsed = tokens;
                            editor.error = None;
                        }
                        Err(error) => editor.error = Some(error),
                    }
                }
                if theme::button(ui, "Отмена").clicked() {
                    close = true;
                }
            });
            ui.allocate_space(Vec2::new(0.0, 2.0));
        });
        if close || modal.should_close() {
            self.editor = None;
        }
    }
}

impl Editor {
    fn new(source: Option<&LuaStrategy>) -> Self {
        match source {
            Some(s) => Self {
                id: Some(s.id.clone()),
                name: s.name.clone(),
                description: s.description.clone(),
                engine: if s.engine == "winws2" { "winws2" } else { "winws" },
                args: s.custom_args.clone().unwrap_or_default().join(" "),
                parsed: s.custom_args.clone().unwrap_or_default(),
                error: None,
            },
            None => Self {
                id: None,
                name: String::new(),
                description: String::new(),
                engine: "winws",
                args: String::new(),
                parsed: Vec::new(),
                error: None,
            },
        }
    }

    fn save(&mut self) -> Result<(), String> {
        let tokens = if self.parsed.is_empty() {
            parse_args(&self.args)?
        } else {
            self.parsed.clone()
        };
        if tokens.is_empty() {
            return Err("Не удалось распознать ни одного аргумента".to_owned());
        }
        let id = self
            .id
            .clone()
            .unwrap_or_else(|| format!("custom-{}", crate::native::backend::now_epoch()));
        crate::platform::custom_profiles::save_custom_profile(LuaStrategy {
            id: id.clone(),
            name: self.name.trim().to_owned(),
            filename: String::new(),
            path: Default::default(),
            size_bytes: 0,
            description: self.description.trim().to_owned(),
            engine: self.engine.to_owned(),
            category: "custom".to_owned(),
            custom_args: Some(tokens),
        })
    }
}

fn parse_args(raw: &str) -> Result<Vec<String>, String> {
    let resolved = crate::platform::process::resolve_binaries().map_err(|e| e.to_string())?;
    let lists_dir = resolved
        .lists_dir
        .unwrap_or_else(|| resolved.bin_dir.join("../lists"));
    Ok(crate::platform::custom_profiles::parse_command_line_args(
        raw.trim(),
        &resolved.bin_dir,
        &lists_dir,
    ))
}
