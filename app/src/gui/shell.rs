//! The window frame: title bar, navigation on the left, the current
//! screen on the right, notices on top.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, TitleBar};
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, FontWeight, SharedString, Window};
use parking_lot::Mutex;

use crate::backend::{Core, Link, NoticeKind, Snapshot};
use crate::engine::SupervisorState;
use crate::instance;
use crate::pages;
use crate::platform::process::LuaStrategy;
use crate::platform::settings::AppSettings;
use crate::theme::{self, color};

/// How often the window looks for changes made by the backend.
const TICK: Duration = Duration::from_millis(50);
const TOAST_LIFETIME: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Home,
    Strategies,
    Tuning,
    ConfigTest,
    Lists,
    Groups,
    Collector,
    Apps,
    Network,
    // Hidden from the navigation for now; the page stays for a later return.
    #[allow(dead_code)]
    Telegram,
    Diagnostics,
    Logs,
    Settings,
}

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "Главная",
            Page::Strategies => "Стратегии",
            Page::Tuning => "Подбор",
            Page::ConfigTest => "Тест конфигов",
            Page::Lists => "Списки доменов",
            Page::Groups => "Группы сайтов",
            Page::Collector => "Сбор адресов",
            Page::Apps => "Приложения",
            Page::Network => "DNS и hosts",
            Page::Telegram => "Telegram",
            Page::Diagnostics => "Диагностика",
            Page::Logs => "Журнал",
            Page::Settings => "Настройки",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "Центр управления",
            Page::Strategies => "Стратегии обхода",
            Page::Tuning => "Подбор стратегии",
            Page::ConfigTest => "Тест конфигов",
            Page::Lists => "Списки доменов",
            Page::Groups => "Группы сайтов со своей стратегией",
            Page::Collector => "Сбор адресов программы",
            Page::Apps => "Разделение по приложениям",
            Page::Network => "DNS и hosts",
            Page::Telegram => "Telegram-мост",
            Page::Diagnostics => "Диагностика",
            Page::Logs => "Журнал службы",
            Page::Settings => "Настройки",
        }
    }

    /// Screen named on the command line (`--page logs`), for layout checks.
    pub fn from_arg(name: &str) -> Option<Page> {
        NAVIGATION
            .iter()
            .flat_map(|(_, pages)| pages.iter().copied())
            .find(|page| format!("{page:?}").eq_ignore_ascii_case(name))
    }

    /// Anchor of docs/GUIDE.md that describes this screen.
    pub fn guide_section(self) -> &'static str {
        match self {
            Page::Home => "home",
            Page::Strategies => "strategies",
            Page::Tuning => "tuning",
            Page::ConfigTest => "configtest",
            Page::Lists => "lists",
            Page::Groups => "groups",
            Page::Collector => "collector",
            Page::Apps => "apps",
            Page::Network => "network",
            Page::Telegram => "start",
            Page::Diagnostics => "diagnostics",
            Page::Logs => "logs",
            Page::Settings => "settings",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Page::Home => IconName::LayoutDashboard,
            Page::Strategies => IconName::Shield,
            Page::Tuning => IconName::WandSparkles,
            Page::ConfigTest => IconName::ListChecks,
            Page::Lists => IconName::List,
            Page::Groups => IconName::Shield,
            Page::Collector => IconName::Radar,
            Page::Apps => IconName::AppWindow,
            Page::Network => IconName::Globe,
            Page::Telegram => IconName::Send,
            Page::Diagnostics => IconName::Stethoscope,
            Page::Logs => IconName::ScrollText,
            Page::Settings => IconName::Settings,
        }
    }
}

/// Navigation groups, top to bottom. An empty caption is the ungrouped top.
const NAVIGATION: [(&str, &[Page]); 4] = [
    ("", &[Page::Home]),
    (
        "ОБХОД",
        &[
            Page::Strategies,
            Page::Tuning,
            Page::ConfigTest,
            Page::Groups,
            Page::Collector,
            Page::Lists,
            Page::Apps,
        ],
    ),
    // Telegram bridge: hidden until it works end to end (2026-12-04).
    ("СЕТЬ", &[Page::Network]),
    ("СЕРВИС", &[Page::Diagnostics, Page::Logs, Page::Settings]),
];

struct Toast {
    kind: NoticeKind,
    text: SharedString,
    born: Instant,
}

/// Strategy a fresh install starts with, and the one that replaces a
/// remembered strategy that is no longer offered.
pub const DEFAULT_STRATEGY: &str = "fs2-alt14";

/// One background operation owned by a screen: the screen starts it,
/// shows a busy state while it runs and takes the result exactly once.
pub struct Slot<T> {
    value: Arc<Mutex<Option<T>>>,
    busy: Arc<AtomicBool>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            value: Arc::new(Mutex::new(None)),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl<T: Send + 'static> Slot<T> {
    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    pub fn take(&self) -> Option<T> {
        self.value.lock().take()
    }

    /// Starts an async operation; the window is redrawn when it finishes.
    pub fn run(&self, bg: &Background, work: impl Future<Output = T> + Send + 'static) {
        if bg.preview {
            return;
        }
        let value = self.value.clone();
        let busy = self.busy.clone();
        let dirty = bg.dirty.clone();
        busy.store(true, Ordering::Release);
        bg.handle.spawn(async move {
            let result = work.await;
            *value.lock() = Some(result);
            busy.store(false, Ordering::Release);
            dirty.store(true, Ordering::Release);
        });
    }

    /// Starts a blocking operation (process spawns, registry, file IO).
    pub fn run_blocking(&self, bg: &Background, work: impl FnOnce() -> T + Send + 'static) {
        if bg.preview {
            return;
        }
        self.run_query(bg, work);
    }

    /// Starts a blocking read that changes nothing on the machine (a list
    /// of processes, icons). Unlike the rest, it also runs in preview.
    pub fn run_query(&self, bg: &Background, work: impl FnOnce() -> T + Send + 'static) {
        let value = self.value.clone();
        let busy = self.busy.clone();
        let dirty = bg.dirty.clone();
        busy.store(true, Ordering::Release);
        bg.handle.spawn(async move {
            let result = tokio::task::spawn_blocking(work)
                .await
                .expect("blocking UI job panicked");
            *value.lock() = Some(result);
            busy.store(false, Ordering::Release);
            dirty.store(true, Ordering::Release);
        });
    }
}

/// What a screen needs to run work off the UI thread.
#[derive(Clone)]
pub struct Background {
    /// Layout-check mode: nothing may reach the system, so work is not
    /// started at all.
    pub preview: bool,
    pub handle: tokio::runtime::Handle,
    pub dirty: Arc<AtomicBool>,
    pub core: Arc<Core>,
}

impl Background {
    /// Runs a backend call; a failure becomes an error notice.
    pub fn run(&self, call: impl Future<Output = Result<(), String>> + Send + 'static) {
        if self.preview {
            return;
        }
        let core = self.core.clone();
        let dirty = self.dirty.clone();
        self.handle.spawn(async move {
            if let Err(error) = call.await {
                core.notify(NoticeKind::Error, error);
            }
            dirty.store(true, Ordering::Release);
        });
    }
}

pub struct Shell {
    pub core: Arc<Core>,
    pub bg: Background,
    pub page: Page,
    pub elevated: bool,
    /// Draw only: no service, no probes (layout checks).
    pub preview: bool,
    pub strategies: Vec<LuaStrategy>,
    pub settings: AppSettings,
    /// Selected inner tab of each screen that has tabs.
    pub tabs: std::collections::HashMap<Page, usize>,
    pub tuning: pages::tuning::State,
    pub network: pages::network::State,
    pub telegram: pages::telegram::State,
    pub diagnostics: pages::diagnostics::State,
    pub settings_page: pages::settings::State,
    pub lists: pages::lists::State,
    pub apps: pages::apps::State,
    pub groups: pages::groups::State,
    pub collector: pages::collector::State,
    pub strategies_page: pages::strategies::State,
    pub config_test: pages::config_test::State,
    pub logs: pages::logs::State,
    toasts: Vec<Toast>,
    last_second: Instant,
    _tray: Option<tray_icon::TrayIcon>,
}

impl Shell {
    pub fn new(
        core: Arc<Core>,
        handle: tokio::runtime::Handle,
        dirty: Arc<AtomicBool>,
        page: Page,
        tab: usize,
        preview: bool,
        plumbing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The backend lives on tokio threads and cannot touch the window;
        // it raises `dirty`, and this loop turns the mark into a redraw.
        // Toasts expire and the uptime counter advances on the same tick.
        let tick_dirty = dirty.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            let changed = tick_dirty.swap(false, Ordering::AcqRel);
            let alive = this.update(cx, |shell, cx| {
                if changed || shell.expire_toasts() || shell.second_passed() {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();

        // Closing the window hides it to the tray; only Quit ends the app.
        if plumbing {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(native) = HasWindowHandle::window_handle(window) {
                if let RawWindowHandle::Win32(win32) = native.as_raw() {
                    instance::set_main_window(win32.hwnd.get());
                }
            }
            window.on_window_should_close(cx, |_, _| {
                if instance::quitting() {
                    true
                } else {
                    instance::hide_main_window();
                    false
                }
            });
        }
        let tray = if plumbing {
            instance::create_tray(core.clone(), handle.clone())
        } else {
            None
        };

        let bg = Background {
            preview,
            handle,
            dirty,
            core: core.clone(),
        };
        let mut settings = crate::platform::settings::load_settings();
        let strategies = crate::platform::process::discover_strategies().unwrap_or_default();
        // The strategy remembered from an earlier version may be one that
        // is no longer offered (zapret1, kinlay0, retired presets): the
        // default takes its place, so "switch on" starts something that
        // is in the list.
        let known = |id: &str| strategies.iter().any(|s| s.id == id);
        let gone = settings.last_strategy_id.as_deref().is_some_and(|id| !known(id));
        if gone && known(DEFAULT_STRATEGY) {
            if !preview {
                let _ = crate::platform::settings::update_settings(|s| {
                    s.last_strategy_id = Some(DEFAULT_STRATEGY.to_owned());
                });
            }
            settings.last_strategy_id = Some(DEFAULT_STRATEGY.to_owned());
        }
        let mut shell = Self {
            core,
            page,
            elevated: preview || crate::platform::is_elevated().unwrap_or(false),
            preview,
            strategies,
            tuning: pages::tuning::State::new(&settings, window, cx),
            network: pages::network::State::new(window, cx),
            telegram: pages::telegram::State::new(window, cx),
            diagnostics: pages::diagnostics::State::new(window, cx),
            settings_page: pages::settings::State::default(),
            lists: pages::lists::State::new(window, cx),
            apps: pages::apps::State::new(window, cx),
            groups: pages::groups::State::new(window, cx),
            collector: pages::collector::State::new(window, cx),
            strategies_page: pages::strategies::State::default(),
            config_test: pages::config_test::State::new(window, cx),
            logs: pages::logs::State::new(window, cx),
            settings,
            tabs: std::iter::once((page, tab)).filter(|(_, tab)| *tab > 0).collect(),
            bg,
            toasts: Vec::new(),
            last_second: Instant::now(),
            _tray: tray,
        };
        shell.enter(page);
        shell
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.enter(page);
            cx.notify();
        }
    }

    /// Loads what the screen needs and tells the poller what to watch.
    fn enter(&mut self, page: Page) {
        self.core
            .set_watch_logs(matches!(page, Page::Logs | Page::Diagnostics));
        self.core
            .set_watch_tg(matches!(page, Page::Telegram | Page::Home));
        self.reload_settings();
        // The program list is a harmless read: it is shown in preview too.
        if page == Page::Apps || page == Page::Collector {
            self.apps.load(&self.bg);
        }
        // The recorder screen asks the service for a recording that may
        // be running; in preview it shows a sample instead.
        if page == Page::Collector {
            self.collector.enter(&self.bg);
        }
        // So are the site groups: one small file.
        if page == Page::Groups {
            self.groups.load(self.preview);
        }
        if self.preview {
            return;
        }
        match page {
            Page::Network => self.network.load(&self.bg),
            Page::Lists => self.lists.load(&self.bg),
            Page::Settings => self.settings_page.load(&self.bg),
            _ => {}
        }
    }

    pub fn reload_settings(&mut self) {
        self.settings = crate::platform::settings::load_settings();
    }

    pub fn reload_strategies(&mut self) {
        self.strategies = crate::platform::process::discover_strategies().unwrap_or_default();
    }

    /// Changes settings on disk and in the window's copy.
    pub fn update_settings(&mut self, change: impl FnOnce(&mut AppSettings)) {
        match crate::platform::settings::update_settings(change) {
            Ok(()) => self.reload_settings(),
            Err(error) => self.err(format!("Не удалось сохранить настройки: {error}")),
        }
    }

    pub fn ok(&self, text: impl Into<String>) {
        self.core.notify(NoticeKind::Success, text);
    }

    pub fn err(&self, text: impl Into<String>) {
        self.core.notify(NoticeKind::Error, text);
    }

    pub fn strategy_name(&self, id: &str) -> String {
        self.strategies
            .iter()
            .find(|s| s.id == id)
            .map_or_else(|| id.to_owned(), |s| s.name.clone())
    }

    /// Drops old toasts; true when the list changed.
    fn expire_toasts(&mut self) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|t| t.born.elapsed() < TOAST_LIFETIME);
        self.toasts.len() != before
    }

    fn second_passed(&mut self) -> bool {
        if self.last_second.elapsed() >= Duration::from_secs(1) {
            self.last_second = Instant::now();
            true
        } else {
            false
        }
    }

    fn title_bar(&self, snap: &Snapshot) -> impl IntoElement {
        let state = snap.link.state();
        let (text, hex) = match state {
            SupervisorState::Running => ("Обход включён", theme::GOOD),
            SupervisorState::Starting => ("Включаем…", theme::WARN),
            SupervisorState::Stopping => ("Выключаем…", theme::WARN),
            SupervisorState::Error => ("Ошибка обхода", theme::BAD),
            SupervisorState::Stopped => ("Обход выключен", theme::TEXT_3),
        };
        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .pl_1()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(theme::TEXT))
                        .child("zapret2"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(theme::dot(hex))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(color(theme::TEXT_2))
                                .child(text),
                        ),
                ),
        )
    }

    fn sidebar(&self, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = theme::accent();
        let (service, service_color) = match &snap.link {
            Link::Connecting => ("Подключение…", theme::TEXT_3),
            Link::Offline => ("Не запущена", theme::TEXT_3),
            Link::Online(_) => ("Подключена", theme::GOOD),
            Link::Broken(_) => ("Нет ответа", theme::BAD),
        };

        let mut nav = div().flex().flex_col().gap_4();
        for (caption, pages) in NAVIGATION {
            let mut group = div().flex().flex_col().gap(px(2.0));
            if !caption.is_empty() {
                group = group.child(div().px_3().pb_1().child(theme::caps(caption)));
            }
            for page in pages.iter().copied() {
                let active = self.page == page;
                let mut item = div()
                    .id(page.label())
                    .relative()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .h(px(36.0))
                    .rounded(px(9.0))
                    .text_size(px(14.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |shell, _, _, cx| shell.go(page, cx)))
                    .child(
                        Icon::new(page.icon())
                            .size_4()
                            .text_color(color(if active { accent } else { theme::TEXT_3 })),
                    )
                    .child(div().flex_1().child(page.label()));
                item = if active {
                    item.bg(theme::tint(accent, 0.10))
                        .text_color(color(theme::TEXT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(
                            // Accent marker on the left edge of the active item.
                            div()
                                .absolute()
                                .left(px(-4.0))
                                .top(px(9.0))
                                .w(px(3.0))
                                .h(px(18.0))
                                .rounded(px(2.0))
                                .bg(color(accent))
                                .shadow(theme::glow(accent, 0.7, 8.0)),
                        )
                } else {
                    item.text_color(color(theme::TEXT_2))
                        .hover(|s| s.bg(color(theme::RAISED)).text_color(color(theme::TEXT)))
                };
                group = group.child(item);
            }
            nav = nav.child(group);
        }

        let footer_row = |name: &'static str, value: &'static str, hex: u32| {
            div()
                .flex()
                .justify_between()
                .text_size(px(12.0))
                .child(div().text_color(color(theme::TEXT_3)).child(name))
                .child(div().text_color(color(hex)).child(value))
        };

        div()
            .w(px(216.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .px_3()
            .pt_4()
            .pb_4()
            .bg(color(theme::SIDEBAR))
            .border_r_1()
            .border_color(color(theme::BORDER_SOFT))
            .child(nav)
            .child(div().flex_1())
            .child(
                // The guide, opened in the browser at this screen's section.
                div()
                    .id("sidebar-guide")
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .mb_3()
                    .h(px(36.0))
                    .rounded(px(9.0))
                    .text_size(px(14.0))
                    .text_color(color(theme::TEXT_2))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::RAISED)).text_color(color(theme::TEXT)))
                    .on_click(cx.listener(|shell, _, _, _| {
                        if shell.preview {
                            return;
                        }
                        if let Err(error) = crate::guide::open(shell.page.guide_section()) {
                            shell.err(error);
                        }
                    }))
                    .child(Icon::new(IconName::BookOpen).size_4().text_color(color(theme::TEXT_3)))
                    .child(div().flex_1().child("Справка"))
                    .child(div().text_color(color(theme::TEXT_3)).child("?")),
            )
            .child(
                div()
                    .px_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(footer_row("Служба", service, service_color))
                    .child(footer_row(
                        "Права",
                        if self.elevated { "Администратор" } else { "Обычные" },
                        if self.elevated { theme::GOOD } else { theme::WARN },
                    ))
                    .child(self.update_row(cx))
                    .child(theme::faint(format!("Версия {}", env!("CARGO_PKG_VERSION")))),
            )
    }

    /// The update check in the sidebar footer, always in sight: one
    /// click checks, and a found update opens the settings tab that
    /// installs it.
    fn update_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::backend::UpdateStage;

        enum Click {
            Check,
            Open,
            Nothing,
        }
        let view = self.core.update_view();
        let (text, hex, click): (String, u32, Click) = match view.stage {
            UpdateStage::Checking => ("проверяем…".into(), theme::TEXT_3, Click::Nothing),
            UpdateStage::Downloading(percent) => (format!("загрузка {percent}%"), theme::WARN, Click::Open),
            UpdateStage::Installing => ("установка…".into(), theme::WARN, Click::Open),
            UpdateStage::Idle => match &view.info {
                Some(info) if info.update_available => {
                    (format!("есть {}", info.latest_version), theme::accent(), Click::Open)
                }
                _ if view.error.is_some() => ("ошибка, повторить".into(), theme::BAD, Click::Check),
                Some(_) => ("нет новых".into(), theme::GOOD, Click::Check),
                None => ("проверить".into(), theme::accent(), Click::Check),
            },
        };
        let mut status = div()
            .id("sidebar-update")
            .text_size(px(12.0))
            .text_color(color(hex))
            .child(text);
        match click {
            Click::Check => {
                status = status
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let core = shell.core.clone();
                        shell.bg.handle.spawn(async move { core.check_updates(true).await });
                        cx.notify();
                    }));
            }
            Click::Open => {
                status = status
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.tabs.insert(Page::Settings, 2);
                        shell.go(Page::Settings, cx);
                        cx.notify();
                    }));
            }
            Click::Nothing => {}
        }
        div()
            .flex()
            .justify_between()
            .items_center()
            .text_size(px(12.0))
            .gap_2()
            .child(div().text_color(color(theme::TEXT_3)).child("Обновления"))
            .child(status)
    }

    fn toasts(&self) -> impl IntoElement {
        let mut stack = div()
            .absolute()
            .bottom_4()
            .right_4()
            .w(px(380.0))
            .flex()
            .flex_col()
            .gap_2();
        for toast in &self.toasts {
            let hex = match toast.kind {
                NoticeKind::Info => theme::TEXT_2,
                NoticeKind::Success => theme::GOOD,
                NoticeKind::Error => theme::BAD,
            };
            stack = stack.child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .p_3()
                    .rounded(px(12.0))
                    .bg(color(theme::RAISED))
                    .border_1()
                    .border_color(theme::tint(hex, 0.45))
                    .shadow_lg()
                    .child(div().pt(px(6.0)).child(theme::dot(hex)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.5))
                            .line_height(px(19.0))
                            .text_color(color(theme::TEXT))
                            .child(toast.text.clone()),
                    ),
            );
        }
        stack
    }
}

impl Shell {
    /// The area under the page title. The log fills it and scrolls inside
    /// itself; every other screen scrolls as a whole, with a scrollbar and
    /// its own scroll position (a fresh screen opens at the top).
    fn page_body(&self, content: gpui_kit::AnyElement) -> gpui_kit::AnyElement {
        use gpui_kit::component::scroll::ScrollableElement;
        if self.page == Page::Logs {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .px_7()
                .pb_6()
                .child(content)
                .into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .px_7()
                    .pb_8()
                    .size_full()
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!("page-{:?}", self.page)))
                    .child(content),
            )
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for notice in self.core.take_notices() {
            self.toasts.push(Toast {
                kind: notice.kind,
                text: notice.text.into(),
                born: Instant::now(),
            });
        }
        let snap = self.core.snapshot();

        let content = match self.page {
            Page::Home => pages::home::render(self, &snap, cx).into_any_element(),
            Page::Strategies => pages::strategies::render(self, &snap, cx).into_any_element(),
            Page::Tuning => pages::tuning::render(self, &snap, window, cx).into_any_element(),
            Page::ConfigTest => pages::config_test::render(self, window, cx).into_any_element(),
            Page::Lists => pages::lists::render(self, window, cx).into_any_element(),
            Page::Groups => pages::groups::render(self, window, cx).into_any_element(),
            Page::Collector => pages::collector::render(self, window, cx).into_any_element(),
            Page::Apps => pages::apps::render(self, &snap, window, cx).into_any_element(),
            Page::Network => pages::network::render(self, window, cx).into_any_element(),
            Page::Telegram => pages::telegram::render(self, &snap, window, cx).into_any_element(),
            Page::Diagnostics => pages::diagnostics::render(self, &snap, window, cx).into_any_element(),
            Page::Logs => pages::logs::render(self, &snap, window, cx).into_any_element(),
            Page::Settings => pages::settings::render(self, &snap, cx).into_any_element(),
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(color(theme::BG))
            .text_color(color(theme::TEXT))
            .child(self.title_bar(&snap))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.sidebar(&snap, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .px_7()
                                    .pt_6()
                                    .pb_4()
                                    .child(theme::title(self.page.title(), 24.0)),
                            )
                            .child(self.page_body(content)),
                    ),
            )
            .child(self.toasts())
    }
}
