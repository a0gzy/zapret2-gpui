//! Window and tray plumbing that egui does not cover: hiding to the tray,
//! restoring from it, the single-instance guard and the tray icon itself.
//!
//! The window is shown and hidden through Win32 directly: while it is
//! hidden eframe stops calling `update`, so the tray handlers (which run on
//! the UI thread inside the message loop) must be able to bring it back
//! without going through a frame.

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::time::Duration;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_HIDE,
        SW_RESTORE, SW_SHOW,
    };

    use crate::native::backend::NoticeKind;
    use crate::native::jobs::Rt;

    static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);

    pub fn set_main_window(hwnd: isize) {
        MAIN_WINDOW.store(hwnd, Ordering::SeqCst);
    }

    fn hwnd() -> Option<HWND> {
        let raw = MAIN_WINDOW.load(Ordering::SeqCst);
        (raw != 0).then_some(HWND(raw as *mut _))
    }

    pub fn show_main_window() {
        if let Some(hwnd) = hwnd() {
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn hide_main_window() {
        if let Some(hwnd) = hwnd() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn main_window_visible() -> bool {
        hwnd().is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() })
    }

    /// Claims the per-session single-instance mutex. A second launch brings
    /// the running window forward and exits. Retries briefly first: the
    /// UAC relaunch starts the elevated copy while the old one is still
    /// exiting.
    pub fn claim_single_instance() -> bool {
        for _ in 0..15 {
            let claimed = unsafe {
                match CreateMutexW(None, false, w!("Local\\zapret2-egui-single-instance")) {
                    Ok(_) => GetLastError() != ERROR_ALREADY_EXISTS,
                    Err(_) => true,
                }
            };
            if claimed {
                return true;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        unsafe {
            if let Ok(existing) = FindWindowW(None, w!("zapret2")) {
                if IsIconic(existing).as_bool() {
                    let _ = ShowWindow(existing, SW_RESTORE);
                } else {
                    let _ = ShowWindow(existing, SW_SHOW);
                }
                let _ = SetForegroundWindow(existing);
            }
        }
        false
    }

    pub struct Tray {
        icon: TrayIcon,
        tooltip: String,
    }

    impl Tray {
        pub fn set_tooltip(&mut self, text: &str) {
            if self.tooltip != text {
                self.tooltip = text.to_owned();
                let _ = self.icon.set_tooltip(Some(text));
            }
        }
    }

    /// Builds the tray icon. Menu and click handlers run on the UI thread,
    /// so they act directly instead of waiting for a frame.
    pub fn create_tray(rt: Rt, quit: impl Fn() + Send + Sync + 'static) -> Option<Tray> {
        let open = MenuItem::with_id("open", "Открыть окно", true, None);
        let start = MenuItem::with_id("start", "Включить обход", true, None);
        let stop = MenuItem::with_id("stop", "Выключить обход", true, None);
        let exit = MenuItem::with_id("quit", "Выход", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &open,
            &PredefinedMenuItem::separator(),
            &start,
            &stop,
            &PredefinedMenuItem::separator(),
            &exit,
        ])
        .ok()?;

        let image = image_rgba(include_bytes!("../../icons/32x32.png"))?;
        let icon = tray_icon::Icon::from_rgba(image.0, image.1, image.2).ok()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("zapret2")
            .with_icon(icon)
            .build()
            .ok()?;

        let ctx = rt.ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let activate = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if activate {
                if main_window_visible() {
                    hide_main_window();
                } else {
                    show_main_window();
                    ctx.request_repaint();
                }
            }
        }));

        MenuEvent::set_event_handler(Some(move |event: MenuEvent| match event.id.as_ref() {
            "open" => {
                show_main_window();
                rt.ctx.request_repaint();
            }
            "start" => {
                let core = rt.core.clone();
                rt.spawn(async move {
                    if let Err(error) = core.start(None).await {
                        core.notify(NoticeKind::Error, error);
                    }
                });
            }
            "stop" => {
                let core = rt.core.clone();
                rt.spawn(async move {
                    if let Err(error) = core.stop().await {
                        core.notify(NoticeKind::Error, error);
                    }
                });
            }
            "quit" => quit(),
            _ => {}
        }));

        Some(Tray {
            icon: tray,
            tooltip: "zapret2".to_owned(),
        })
    }

    fn image_rgba(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
        let icon = eframe::icon_data::from_png_bytes(png).ok()?;
        Some((icon.rgba, icon.width, icon.height))
    }
}
