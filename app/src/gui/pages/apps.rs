//! Per-app split: which programs go through the bypass.
//!
//! Two columns: the chosen programs on the left, the running ones on the
//! right; a click moves a program between them.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{div, img, px, Context, Entity, FontWeight, Image, ImageFormat, Window};

use super::{busy, field, new_input, set_text, text_of, toggle};
use crate::backend::{NoticeKind, Snapshot};
use crate::platform::app_split::{self, AppInfo};
use crate::platform::settings::AppSplitMode;
use crate::shell::{Background, Shell, Slot};
use crate::theme::{self, color};

/// Rows drawn in the running list at once.
const SHOWN: usize = 200;

pub struct State {
    pub(super) running: Vec<AppInfo>,
    pub(super) load: Slot<Vec<AppInfo>>,
    /// Unsaved choice; None = same as the settings.
    draft: Option<(AppSplitMode, BTreeSet<String>)>,
    show_system: bool,
    filter: Entity<InputState>,
    path: Entity<InputState>,
    /// Program icons by normalized path; None = the program has no icon.
    icons: HashMap<String, Option<Arc<Image>>>,
    icons_job: Slot<Vec<(String, Option<Vec<u8>>)>>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let filter = new_input("Поиск программы", window, cx);
        cx.subscribe(&filter, |_: &mut Shell, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            running: Vec::new(),
            load: Slot::default(),
            draft: None,
            show_system: false,
            filter,
            path: new_input(r"C:\Games\game.exe", window, cx),
            icons: HashMap::new(),
            icons_job: Slot::default(),
        }
    }

    pub fn load(&mut self, bg: &Background) {
        if !self.load.busy() {
            self.load.run_query(bg, app_split::list_running_apps);
        }
    }

    /// Reads the icons that are not cached yet, off the UI thread.
    fn request_icons(&mut self, bg: &Background, paths: impl Iterator<Item = String>) {
        if self.icons_job.busy() {
            return;
        }
        let missing: Vec<String> = paths
            .filter(|p| !self.icons.contains_key(p))
            .take(64)
            .collect();
        if missing.is_empty() {
            return;
        }
        self.icons_job.run_query(bg, move || {
            missing
                .into_iter()
                .map(|path| {
                    let png = crate::icons::exe_icon(&path)
                        .map(|(size, rgba)| encode_png(size as u32, size as u32, &rgba));
                    (path, png)
                })
                .collect()
        });
    }
}

/// The choice being edited: the draft, or what the settings hold.
fn current(shell: &Shell) -> (AppSplitMode, BTreeSet<String>) {
    shell.apps.draft.clone().unwrap_or_else(|| {
        (
            shell.settings.app_split_mode,
            shell
                .settings
                .app_split_list
                .iter()
                .map(|p| app_split::normalize_app_path(p))
                .collect(),
        )
    })
}

fn edit(shell: &mut Shell, change: impl FnOnce(&mut AppSplitMode, &mut BTreeSet<String>)) {
    let (mut mode, mut apps) = current(shell);
    change(&mut mode, &mut apps);
    shell.apps.draft = Some((mode, apps));
}

pub fn render(
    shell: &mut Shell,
    _snap: &Snapshot,
    _window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let (mode, apps) = current(shell);
    refresh(shell, &apps);

    let mut page = div().flex().flex_col().gap_4();
    if shell.apps.draft.is_some() {
        page = page.child(unsaved_bar(cx));
    }
    page.child(mode_card(shell, mode, cx)).child(
        div()
            .flex()
            .items_start()
            .gap_4()
            .child(chosen_card(shell, mode, &apps, cx))
            .child(running_card(
                shell,
                &apps,
                "app-running",
                "Внутри одного браузера разделить вкладки нельзя: это один exe. Лаунчеры и их помощники — отдельные exe, отмечать нужно каждый.",
                cx,
                toggle_app,
            )),
    )
}

/// Takes the finished background reads (the running programs, icons) and
/// asks for the icons of the running programs and of `chosen`. The
/// address recorder screen shares the list and the icons.
pub(super) fn refresh(shell: &mut Shell, chosen: &BTreeSet<String>) {
    if let Some(list) = shell.apps.load.take() {
        shell.apps.running = list;
    }
    if let Some(loaded) = shell.apps.icons_job.take() {
        for (path, png) in loaded {
            let image = png.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
            shell.apps.icons.insert(path, image);
        }
    }
    let wanted: Vec<String> = chosen
        .iter()
        .cloned()
        .chain(
            shell
                .apps
                .running
                .iter()
                .map(|a| app_split::normalize_app_path(&a.path)),
        )
        .collect();
    let bg = shell.bg.clone();
    shell.apps.request_icons(&bg, wanted.into_iter());
}

/// Moves a program between the chosen and the running column.
fn toggle_app(shell: &mut Shell, path: String) {
    edit(shell, |_, apps| {
        if !apps.remove(&path) {
            apps.insert(path);
        }
    });
}

fn unsaved_bar(cx: &mut Context<Shell>) -> impl IntoElement {
    theme::hero_card(theme::accent(), 0.10).child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Есть несохранённые изменения"),
            )
            .child(
                theme::button("Отменить")
                    .id("apps-cancel")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.apps.draft = None;
                        cx.notify();
                    })),
            )
            .child(
                theme::primary_button("Применить")
                    .id("apps-apply")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let (mode, apps) = current(shell);
                        let list: Vec<String> = apps.into_iter().take(100).collect();
                        shell.update_settings(|s| {
                            s.app_split_mode = mode;
                            s.app_split_list = list;
                        });
                        shell.apps.draft = None;
                        shell.ok("Разделение по приложениям сохранено");
                        let core = shell.core.clone();
                        shell.bg.run(async move {
                            if core.restart_if_running().await? {
                                core.notify(NoticeKind::Info, "Обход перезапущен с новыми настройками");
                            }
                            Ok(())
                        });
                        cx.notify();
                    })),
            ),
    )
}

fn mode_card(shell: &Shell, mode: AppSplitMode, cx: &mut Context<Shell>) -> impl IntoElement {
    let options = [
        (AppSplitMode::Disabled, "Все программы", "Обход для всех приложений, как обычно."),
        (AppSplitMode::Allowlist, "Только выбранные", "Через обход идут только отмеченные программы, остальные напрямую."),
        (AppSplitMode::Blocklist, "Кроме выбранных", "Отмеченные программы идут напрямую, остальные через обход."),
    ];
    let mut segments = theme::segments();
    let mut hint = "";
    for (index, (value, label, text)) in options.into_iter().enumerate() {
        if value == mode {
            hint = text;
        }
        segments = segments.child(
            theme::segment(label, value == mode)
                .id(("apps-mode", index))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    edit(shell, |mode, _| *mode = value);
                    cx.notify();
                })),
        );
    }
    theme::card()
        .child(theme::setting_row(
            "Какие программы идут через обход",
            hint,
            segments,
        ))
        .child(theme::faint(
            "Разделение работает на стратегиях zapret2 (Lua-пресеты, Ultimate и созданные конфиги). На стратегиях zapret1 (Flowseal) оно не действует.",
        ))
        .when(!shell.elevated, |card| {
            card.child(theme::faint("Список запущенных программ неполный без прав администратора."))
        })
}

/// One program: icon, name, path. A click hands its path to `on_click`
/// (the screen moves it to the other column).
pub(super) fn program_row(
    shell: &Shell,
    id: (&'static str, usize),
    name: String,
    path: String,
    chosen: bool,
    cx: &mut Context<Shell>,
    on_click: impl Fn(&mut Shell, String) + 'static,
) -> impl IntoElement {
    let toggled = path.clone();
    let icon = match shell.apps.icons.get(&path).cloned().flatten() {
        Some(image) => img(image).size(px(24.0)).flex_none().into_any_element(),
        None => div()
            .size(px(24.0))
            .flex_none()
            .rounded(px(6.0))
            .bg(color(theme::HOVER))
            .into_any_element(),
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .h(px(46.0))
        .rounded(px(9.0))
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::RAISED)))
        .on_click(cx.listener(move |shell, _, _, cx| {
            on_click(shell, toggled.clone());
            cx.notify();
        }))
        .child(icon)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(color(theme::TEXT_3))
                        .truncate()
                        .child(path),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(12.0))
                .text_color(color(if chosen { theme::TEXT_3 } else { theme::accent() }))
                .child(if chosen { "убрать" } else { "добавить" }),
        )
}

pub(super) fn name_of(path: &str) -> String {
    path.rsplit('\\').next().unwrap_or(path).to_owned()
}

fn chosen_card(
    shell: &Shell,
    mode: AppSplitMode,
    apps: &BTreeSet<String>,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let (caption, note) = match mode {
        AppSplitMode::Allowlist => ("ЧЕРЕЗ ОБХОД", "Только эти программы идут через обход."),
        AppSplitMode::Blocklist => ("НАПРЯМУЮ, БЕЗ ОБХОДА", "Эти программы обход не трогает."),
        AppSplitMode::Disabled => (
            "ВЫБРАННЫЕ ПРОГРАММЫ",
            "Список не действует, пока выбран режим «Все программы».",
        ),
    };
    let mut card = theme::card()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(theme::caps(caption))
                .child(theme::pill(apps.len().to_string(), theme::TEXT_2)),
        )
        .child(theme::faint(note))
        .child(div().h(px(4.0)));
    if apps.is_empty() {
        card = card.child(theme::muted("Пока пусто. Нажмите на программу справа, чтобы добавить её сюда."));
    }
    let mut list = div().flex().flex_col().gap_1();
    for (index, path) in apps.iter().enumerate() {
        list = list.child(program_row(
            shell,
            ("app-chosen", index),
            name_of(path),
            path.clone(),
            true,
            cx,
            toggle_app,
        ));
    }
    if !apps.is_empty() {
        card = card.child(theme::scroll_box("apps-chosen", 400.0).child(list));
    }
    card.child(div().h(px(4.0)))
        .child(theme::divider())
        .child(theme::faint("Программа не запущена? Добавьте её по полному пути к exe."))
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(gpui_kit::component::input::Input::new(&shell.apps.path)))
                .child(
                    theme::button("Добавить")
                        .id("apps-add-path")
                        .on_click(cx.listener(|shell, _, window, cx| {
                            let path = text_of(&shell.apps.path, cx);
                            if !path.to_lowercase().ends_with(".exe") {
                                shell.err("Укажите полный путь к файлу .exe");
                                return;
                            }
                            let path = app_split::normalize_app_path(&path);
                            edit(shell, |_, apps| {
                                apps.insert(path);
                            });
                            set_text(&shell.apps.path, "", window, cx);
                            cx.notify();
                        })),
                ),
        )
}

/// The running programs that are not in `apps`, with the search field.
/// A click on a row hands its path to `on_click`.
pub(super) fn running_card(
    shell: &Shell,
    apps: &BTreeSet<String>,
    row_id: &'static str,
    note: &'static str,
    cx: &mut Context<Shell>,
    on_click: fn(&mut Shell, String),
) -> impl IntoElement {
    let state = &shell.apps;
    let windir = std::env::var("WINDIR")
        .unwrap_or_else(|_| r"C:\Windows".to_owned())
        .to_lowercase();
    let filter = text_of(&state.filter, cx).to_lowercase();

    let mut card = theme::card()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(theme::caps("ЗАПУЩЕННЫЕ ПРОГРАММЫ"))
                .child(div().flex_1())
                .child(
                    theme::link("Обновить")
                        .id("apps-reload")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            let bg = shell.bg.clone();
                            shell.apps.load(&bg);
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(field(&state.filter, 200.0))
                .child(div().flex_1())
                .child(theme::faint("Системные"))
                .child(toggle("apps-system", state.show_system, cx, |shell, on, _| {
                    shell.apps.show_system = on;
                })),
        );
    if state.load.busy() && state.running.is_empty() {
        card = card.child(busy("Читаем список программ…"));
    }
    let mut seen = BTreeSet::new();
    let mut index = 0;
    let mut list = div().flex().flex_col().gap_1();
    for app in &state.running {
        let path = app_split::normalize_app_path(&app.path);
        if apps.contains(&path) || !seen.insert(path.clone()) {
            continue;
        }
        if !state.show_system && path.starts_with(&windir) {
            continue;
        }
        if !filter.is_empty() && !path.contains(&filter) && !app.name.to_lowercase().contains(&filter) {
            continue;
        }
        if index >= SHOWN {
            break;
        }
        list = list.child(program_row(shell, (row_id, index), app.name.clone(), path, false, cx, on_click));
        index += 1;
    }
    if index > 0 {
        card = card.child(theme::scroll_box(row_id, 460.0).child(list));
    }
    if index == 0 && !state.load.busy() {
        card = card.child(theme::muted(if shell.preview {
            "Предпросмотр: список программ не запрашивается."
        } else {
            "Ничего не найдено."
        }));
    }
    card.child(div().h(px(4.0))).child(theme::faint(note))
}

/// Encodes RGBA pixels as an uncompressed PNG: enough to hand a small
/// icon to the image loader without an encoder dependency.
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }

    // Scanlines, each prefixed with filter type 0.
    let stride = width as usize * 4;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for row in rgba.chunks(stride).take(height as usize) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    // zlib stream of stored (uncompressed) deflate blocks.
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw.chunks(0xffff).peekable();
    while let Some(block) = blocks.next() {
        zlib.push(u8::from(blocks.peek().is_none()));
        zlib.extend_from_slice(&(block.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]); // 8 bits, RGBA
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}
