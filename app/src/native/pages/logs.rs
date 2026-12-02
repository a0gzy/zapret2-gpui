use eframe::egui::{self, Color32, RichText};

use crate::engine::LogEntry;
use crate::native::app::Shared;
use crate::native::jobs::Job;
use crate::native::theme::{self, BAD, TEXT, TEXT_2, TEXT_3, WARN};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Level {
    #[default]
    All,
    Problems,
    Errors,
}

pub struct LogsPage {
    query: String,
    level: Level,
    follow: bool,
    clear: Job<Result<(), String>>,
}

impl Default for LogsPage {
    fn default() -> Self {
        Self {
            query: String::new(),
            level: Level::All,
            follow: true,
            clear: Job::default(),
        }
    }
}

impl LogsPage {
    pub fn show(&mut self, ui: &mut egui::Ui, shared: &mut Shared) {
        if let Some(Err(error)) = self.clear.take() {
            shared.err(error);
        }
        let logs = shared.snap.logs.clone();
        ui.horizontal(|ui| {
            theme::input(ui, &mut self.query, "Поиск в журнале", 240.0);
            if let Some(level) = theme::segmented(
                ui,
                self.level,
                &[
                    (Level::All, "Все"),
                    (Level::Problems, "Предупреждения"),
                    (Level::Errors, "Ошибки"),
                ],
            ) {
                self.level = level;
            }
            theme::check(ui, &mut self.follow, RichText::new("Автопрокрутка").size(13.5));
        });
        ui.add_space(10.0);

        let query = self.query.trim().to_lowercase();
        let shown: Vec<&LogEntry> = logs
            .iter()
            .filter(|e| match self.level {
                Level::All => true,
                Level::Problems => matches!(e.level.as_str(), "warn" | "error" | "stderr"),
                Level::Errors => e.level == "error",
            })
            .filter(|e| query.is_empty() || e.message.to_lowercase().contains(&query))
            .collect();

        let height = (ui.ctx().content_rect().height() - 210.0).max(300.0);
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(14, 16, 19))
            .stroke(egui::Stroke::new(1.0_f32, theme::BORDER))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(height);
                if shown.is_empty() {
                    ui.label(theme::muted(if logs.is_empty() {
                        match &shared.snap.link {
                            crate::native::backend::Link::Online(_) => "Записей пока нет.",
                            _ => "Служба не запущена. Включите обход, чтобы увидеть вывод движка.",
                        }
                    } else {
                        "Ничего не найдено."
                    }));
                    return;
                }
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
                egui::ScrollArea::vertical()
                    .id_salt("log-scroll")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .stick_to_bottom(self.follow)
                    .show_rows(ui, row_height, shown.len(), |ui, range| {
                        for entry in &shown[range] {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(clock(entry.timestamp))
                                        .monospace()
                                        .color(TEXT_3),
                                );
                                ui.label(
                                    RichText::new(entry.message.replace('\n', " "))
                                        .monospace()
                                        .color(level_color(&entry.level)),
                                );
                            });
                        }
                    });
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if !logs.is_empty() {
                ui.label(theme::faint(format!(
                    "Последние {} службы",
                    theme::plural(logs.len(), "запись", "записи", "записей")
                )));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::button_enabled(ui, !self.clear.busy() && !logs.is_empty(), "Очистить").clicked() {
                    let core = shared.rt.core.clone();
                    self.clear.run(&shared.rt, async move { core.clear_logs().await });
                }
                if theme::button_enabled(ui, !logs.is_empty(), "Копировать").clicked() {
                    let text: String = logs
                        .iter()
                        .map(|e| format!("[{}] {}\n", e.level, e.message))
                        .collect();
                    ui.ctx().copy_text(text);
                    shared.ok("Журнал скопирован");
                }
                if theme::button(ui, "Папка с логами").clicked() {
                    if let Err(error) = crate::engine::FileLogger::open_log_dir_in_explorer() {
                        shared.err(format!("Не удалось открыть папку с логами: {error}"));
                    }
                }
            });
        });
    }
}

fn level_color(level: &str) -> Color32 {
    match level {
        "error" => BAD,
        "warn" | "stderr" => WARN,
        "info" => TEXT,
        _ => TEXT_2,
    }
}

/// Local wall-clock time of a log entry (the timestamp is Unix millis or
/// seconds depending on the source; both are handled).
fn clock(timestamp: u64) -> String {
    let secs = if timestamp > 10_000_000_000 {
        timestamp / 1000
    } else {
        timestamp
    };
    let offset = local_offset_secs();
    let day = (secs as i64 + offset).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", day / 3600, day % 3600 / 60, day % 60)
}

#[cfg(windows)]
fn local_offset_secs() -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        let mut info = TIME_ZONE_INFORMATION::default();
        let kind = unsafe { GetTimeZoneInformation(&mut info) };
        let mut bias = info.Bias;
        if kind == 2 {
            bias += info.DaylightBias;
        }
        -(bias as i64) * 60
    })
}

#[cfg(not(windows))]
fn local_offset_secs() -> i64 {
    0
}
