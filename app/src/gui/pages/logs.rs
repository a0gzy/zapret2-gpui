//! The service log, newest at the bottom: a read-only text field that
//! fills the screen, scrolls by itself, follows new lines and lets the
//! user select and copy text.

use std::sync::Arc;

use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{div, px, ClipboardItem, Context, Entity, Window};

use crate::backend::{Link, Snapshot};
use crate::engine::supervisor::LogEntry;
use crate::shell::Shell;
use crate::theme;

use super::{field, new_input, text_of};

pub struct State {
    view: Entity<TextareaState>,
    /// Log the view shows; a new Arc from the backend means new lines.
    shown: Option<Arc<Vec<LogEntry>>>,
    /// Jump to the newest line whenever lines arrive.
    follow: bool,
    /// New lines wait while the user holds a selection.
    held: bool,
    /// Search field: only the lines that contain the text are shown.
    search: Entity<InputState>,
    /// The search text the view was built with (lower case).
    applied: String,
    /// Lines that passed the search.
    matched: usize,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let search = new_input("Поиск по журналу", window, cx);
        // Typing filters at once: redraw the screen on every change.
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            view: cx.new(|cx| TextareaState::new(window, cx)),
            shown: None,
            follow: true,
            held: false,
            search,
            applied: String::new(),
            matched: 0,
        }
    }
}

/// The log as text, one entry per line. With a search text (lower
/// case) only the lines that contain it, in any letter case; returns the
/// text and how many lines it has.
fn log_text(logs: &[LogEntry], query: &str) -> (String, usize) {
    let mut text = String::with_capacity(logs.len() * 80);
    let mut lines = 0;
    for entry in logs {
        if !query.is_empty() && !entry.message.to_lowercase().contains(query) {
            continue;
        }
        lines += 1;
        let mark = match entry.level.as_str() {
            "error" | "stderr" => "ОШИБКА  ",
            "warn" => "ВНИМАНИЕ  ",
            _ => "",
        };
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&clock(entry.timestamp));
        text.push_str("  ");
        text.push_str(mark);
        text.push_str(entry.message.trim_end());
    }
    (text, lines)
}

/// Puts the current log into the view unless the user is selecting text.
fn sync(shell: &mut Shell, snap: &Snapshot, window: &mut Window, cx: &mut Context<Shell>) {
    let preview = shell.preview;
    let query = text_of(&shell.logs.search, cx).to_lowercase();
    let state = &mut shell.logs;
    let searched = query != state.applied;
    if !searched && state.shown.as_ref().is_some_and(|shown| Arc::ptr_eq(shown, &snap.logs)) {
        return;
    }
    // Layout checks (--preview) talk to no service: show sample lines.
    let sample;
    let logs: &[LogEntry] = if preview && snap.logs.is_empty() {
        sample = (0..120u64)
            .map(|i| LogEntry {
                timestamp: 1_764_000_000 + i * 7,
                level: match i % 17 {
                    5 => "warn",
                    11 => "error",
                    _ => "info",
                }
                .to_owned(),
                message: format!("sample line {i}: winws2 profile {} applied, filter tcp 80,443 udp 443", i % 5),
            })
            .collect::<Vec<_>>();
        &sample
    } else {
        &snap.logs
    };
    let selecting = !state.view.read(cx).selected_range().is_empty();
    // A new search text is applied at once, selection or not.
    if selecting && state.shown.is_some() && !searched {
        state.held = true;
        return;
    }
    let (text, matched) = log_text(logs, &query);
    state.matched = matched;
    state.applied = query;
    let follow = state.follow;
    state.view.update(cx, |view, cx| {
        let y = view.scroll_y_f64();
        if searched {
            view.set_selected_range(0..0, cx);
        }
        view.set_value(text, window, cx);
        // Clamped to the content after layout: a huge offset is the end.
        view.set_scroll_y_f64(if follow { -1.0e9 } else { y }, cx);
    });
    state.shown = Some(snap.logs.clone());
    state.held = false;
}

pub fn render(shell: &mut Shell, snap: &Snapshot, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    sync(shell, snap, window, cx);
    let total = snap.logs.len();
    let core = shell.core.clone();
    let state = &shell.logs;

    let status = if state.held {
        "Новые строки ждут, пока выделен текст — щёлкните в журнале, чтобы снять выделение.".to_owned()
    } else if total == 0 {
        match snap.link {
            Link::Online(_) => "Журнал пуст.".to_owned(),
            _ => "Служба не запущена: журнал появится, когда вы включите обход.".to_owned(),
        }
    } else if state.applied.is_empty() {
        format!("Строк: {total}. Текст можно выделить мышью и скопировать Ctrl+C.")
    } else {
        format!("Найдено строк: {} из {total}.", state.matched)
    };

    let follow = state.follow;
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(theme::muted(status).flex_1().min_w_0())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(field(&state.search, 220.0))
                .child(
                    theme::segment("Следить за новыми", follow)
                        .id("logs-follow")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.logs.follow = !shell.logs.follow;
                            if shell.logs.follow {
                                // Catch up at once, held lines included.
                                shell.logs.shown = None;
                                shell.logs.view.update(cx, |view, cx| {
                                    view.set_selected_range(0..0, cx);
                                    view.set_scroll_y_f64(-1.0e9, cx);
                                });
                            }
                            cx.notify();
                        })),
                )
                .child(
                    theme::button("Копировать всё")
                        .id("logs-copy")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            let text = shell.logs.view.read(cx).value().to_string();
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            shell.ok("Журнал скопирован");
                            cx.notify();
                        })),
                )
                .child(
                    theme::button("Очистить")
                        .id("logs-clear")
                        .on_click(cx.listener(move |shell, _, _, _| {
                            let core = core.clone();
                            shell.bg.run(async move { core.clear_logs().await });
                        })),
                ),
        );

    div()
        .size_full()
        .flex()
        .flex_col()
        .gap_3()
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h(px(200.0))
                .child(Textarea::new(&state.view).readonly(true).h_full()),
        )
}

/// Local wall-clock time of a log entry (the timestamp is Unix millis or
/// seconds depending on the source; both are handled).
fn clock(timestamp: u64) -> String {
    let secs = if timestamp > 10_000_000_000 {
        timestamp / 1000
    } else {
        timestamp
    };
    let day = (secs as i64 + local_offset_secs()).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", day / 3600, day % 3600 / 60, day % 60)
}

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
