//! The service log, newest at the bottom.

use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context};

use crate::backend::{Link, Snapshot};
use crate::shell::Shell;
use crate::theme::{self, color};

/// Rows drawn at once: the tail of the log is what matters while watching.
const SHOWN: usize = 400;

pub fn render(shell: &mut Shell, snap: &Snapshot, cx: &mut Context<Shell>) -> impl IntoElement {
    let total = snap.logs.len();
    let core = shell.core.clone();
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .child(theme::muted(if total > SHOWN {
            format!("Показаны последние {SHOWN} строк из {total}")
        } else {
            format!("Строк: {total}")
        }))
        .child(
            theme::button("Очистить")
                .id("logs-clear")
                .on_click(cx.listener(move |shell, _, _, _| {
                    let core = core.clone();
                    shell.bg.run(async move { core.clear_logs().await });
                })),
        );

    let mut list = theme::card().gap_1();
    if total == 0 {
        list = list.child(theme::muted(match snap.link {
            Link::Online(_) => "Журнал пуст.",
            _ => "Служба не запущена: журнал появится, когда вы включите обход.",
        }));
    }
    for entry in snap.logs.iter().skip(total.saturating_sub(SHOWN)) {
        let hex = match entry.level.as_str() {
            "error" | "stderr" => theme::BAD,
            "warn" => theme::WARN,
            _ => theme::TEXT_2,
        };
        list = list.child(
            div()
                .flex()
                .gap_3()
                .text_size(px(12.5))
                .child(
                    div()
                        .flex_none()
                        .w(px(62.0))
                        .text_color(color(theme::TEXT_3))
                        .child(clock(entry.timestamp)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(color(hex))
                        .child(entry.message.clone()),
                ),
        );
    }

    div().flex().flex_col().gap_3().child(header).child(list)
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
