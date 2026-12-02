mod apps;
mod diagnostics;
mod home;
mod lists;
mod logs;
mod network;
mod settings;
mod strategies;
mod telegram;

use eframe::egui;

use super::app::Shared;
use super::backend::Core;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Strategies,
    Lists,
    Apps,
    Network,
    Telegram,
    Diagnostics,
    Logs,
    Settings,
}

impl Page {
    pub const ALL: [Page; 9] = [
        Page::Home,
        Page::Strategies,
        Page::Lists,
        Page::Apps,
        Page::Network,
        Page::Telegram,
        Page::Diagnostics,
        Page::Logs,
        Page::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "Главная",
            Page::Strategies => "Стратегии",
            Page::Lists => "Списки доменов",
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
            Page::Lists => "Списки доменов",
            Page::Apps => "Разделение по приложениям",
            Page::Network => "DNS, hosts и скорость",
            Page::Telegram => "Telegram-мост",
            Page::Diagnostics => "Диагностика",
            Page::Logs => "Журнал службы",
            Page::Settings => "Настройки",
        }
    }
}

#[derive(Default)]
pub struct Pages {
    home: home::HomePage,
    strategies: strategies::StrategiesPage,
    lists: lists::ListsPage,
    apps: apps::AppsPage,
    network: network::NetworkPage,
    telegram: telegram::TelegramPage,
    diagnostics: diagnostics::DiagnosticsPage,
    logs: logs::LogsPage,
    settings: settings::SettingsPage,
}

impl Pages {
    pub fn on_enter(&mut self, page: Page, shared: &mut Shared) {
        match page {
            Page::Home => self.home.on_enter(shared),
            Page::Lists => self.lists.on_enter(shared),
            Page::Apps => self.apps.on_enter(shared),
            Page::Network => self.network.on_enter(shared),
            Page::Settings => self.settings.on_enter(shared),
            _ => {}
        }
    }

    /// Tells the poller which optional data the visible page needs.
    pub fn set_watchers(&self, page: Page, core: &Core) {
        core.set_watch_logs(matches!(page, Page::Logs | Page::Diagnostics));
        core.set_watch_tg(matches!(page, Page::Telegram | Page::Home));
    }

    pub fn show(&mut self, page: Page, ui: &mut egui::Ui, shared: &mut Shared) {
        match page {
            Page::Home => self.home.show(ui, shared),
            Page::Strategies => self.strategies.show(ui, shared),
            Page::Lists => self.lists.show(ui, shared),
            Page::Apps => self.apps.show(ui, shared),
            Page::Network => self.network.show(ui, shared),
            Page::Telegram => self.telegram.show(ui, shared),
            Page::Diagnostics => self.diagnostics.show(ui, shared),
            Page::Logs => self.logs.show(ui, shared),
            Page::Settings => self.settings.show(ui, shared),
        }
    }
}
