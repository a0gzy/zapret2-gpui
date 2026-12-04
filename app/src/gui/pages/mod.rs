//! Screens of the window. Each one is a function that draws from the
//! shell state and the latest backend snapshot.

pub mod apps;
pub mod collector;
pub mod config_test;
pub mod diagnostics;
pub mod doh;
pub mod groups;
pub mod home;
pub mod lists;
pub mod logs;
pub mod network;
pub mod settings;
pub mod strategies;
pub mod telegram;
pub mod tuning;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, App, Context, Div, ElementId, Entity, SharedString, Window};

use crate::engine::probes::ProbeStatus;
use crate::shell::Shell;
use crate::theme::{self, color};

/// A text field of a fixed width.
pub fn field(state: &Entity<InputState>, width: f32) -> Div {
    div().w(px(width)).flex_none().child(Input::new(state))
}

/// Creates the state of a text field with a placeholder.
pub fn new_input(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

/// Trimmed text of a field.
pub fn text_of(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_owned()
}

/// Replaces the text of a field.
pub fn set_text(
    state: &Entity<InputState>,
    text: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let text = text.into();
    state.update(cx, |input, cx| input.set_value(text, window, cx));
}

/// An on/off switch bound to a shell method.
pub fn toggle(
    id: impl Into<ElementId>,
    on: bool,
    cx: &mut Context<Shell>,
    change: impl Fn(&mut Shell, bool, &mut Context<Shell>) + 'static,
) -> Switch {
    Switch::new(id)
        .checked(on)
        .on_click(cx.listener(move |shell, checked: &bool, _, cx| {
            change(shell, *checked, cx);
            cx.notify();
        }))
}

/// "Working…" line with a spinner.
pub fn busy(text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(Spinner::new().color(theme::tint(theme::accent(), 1.0)))
        .child(theme::muted(text))
}

pub fn status_text(status: ProbeStatus) -> &'static str {
    match status {
        ProbeStatus::Operational => "Работает",
        ProbeStatus::Degraded => "Медленно",
        ProbeStatus::Blocked => "Недоступен",
        ProbeStatus::Checking => "Нет данных",
    }
}

pub fn status_color(status: ProbeStatus) -> u32 {
    match status {
        ProbeStatus::Operational => theme::GOOD,
        ProbeStatus::Degraded => theme::WARN,
        ProbeStatus::Blocked => theme::BAD,
        ProbeStatus::Checking => theme::TEXT_3,
    }
}

/// Status light with its word, e.g. "● Работает".
pub fn status_line(status: ProbeStatus) -> Div {
    let hex = status_color(status);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(theme::dot(hex))
        .child(
            div()
                .text_size(px(13.0))
                .text_color(color(hex))
                .child(status_text(status)),
        )
}

/// Selected inner tab of the current screen.
pub fn tab_of(shell: &Shell) -> usize {
    shell.tabs.get(&shell.page).copied().unwrap_or(0)
}

/// Strip of inner tabs for the current screen: long screens are split
/// into tabs instead of one scroll. `labels` pairs a caption with an
/// optional counter shown next to it.
pub fn tab_strip(
    shell: &Shell,
    labels: &[(&'static str, Option<usize>)],
    cx: &mut Context<Shell>,
) -> Div {
    let current = tab_of(shell).min(labels.len().saturating_sub(1));
    let accent = theme::accent();
    let mut strip = div()
        .flex()
        .gap_1()
        .border_b_1()
        .border_color(color(theme::BORDER_SOFT));
    for (index, (label, count)) in labels.iter().enumerate() {
        let active = index == current;
        let mut item = div()
            .id(("inner-tab", index))
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(38.0))
            .text_size(px(14.0))
            .cursor_pointer()
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.tabs.insert(shell.page, index);
                cx.notify();
            }))
            .child(*label);
        if let Some(count) = count {
            item = item.child(
                div()
                    .px(px(6.0))
                    .rounded(px(8.0))
                    .bg(color(theme::RAISED))
                    .text_size(px(11.0))
                    .text_color(color(theme::TEXT_3))
                    .child(count.to_string()),
            );
        }
        item = if active {
            item.text_color(color(theme::TEXT))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(
                    div()
                        .absolute()
                        .left(px(10.0))
                        .right(px(10.0))
                        .bottom(px(-1.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(color(accent)),
                )
        } else {
            item.text_color(color(theme::TEXT_2))
                .hover(|s| s.text_color(color(theme::TEXT)))
        };
        strip = strip.child(item);
    }
    strip
}
