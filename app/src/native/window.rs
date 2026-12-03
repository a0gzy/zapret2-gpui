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
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, WAIT_OBJECT_0,
    };
    use windows::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
        WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
        ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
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
    /// the running window forward right away and exits.
    ///
    /// The retries cover two short races: the UAC relaunch starts the
    /// elevated copy while the old one is still exiting, and a copy that
    /// holds the mutex may not have created its window yet.
    pub fn claim_single_instance() -> bool {
        for _ in 0..15 {
            if try_claim_mutex() {
                return true;
            }
            if let Some((window, pid)) = find_other_instance() {
                activate(window);
                // A live owner keeps the window: this launch is done. An
                // owner that goes away right now was the copy being
                // replaced, so try to take over from it.
                if !exited_within(pid, Duration::from_millis(400)) {
                    return false;
                }
                continue;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    }

    fn try_claim_mutex() -> bool {
        unsafe {
            match CreateMutexW(None, false, w!("Local\\zapret2-egui-single-instance")) {
                Ok(handle) => {
                    if GetLastError() != ERROR_ALREADY_EXISTS {
                        // Kept open until the process exits.
                        return true;
                    }
                    // Close our reference: an open handle would keep the
                    // mutex alive after its owner exits and every later
                    // attempt would see ERROR_ALREADY_EXISTS.
                    let _ = CloseHandle(handle);
                    false
                }
                Err(_) => true,
            }
        }
    }

    fn activate(window: HWND) {
        unsafe {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            } else {
                let _ = ShowWindow(window, SW_SHOW);
            }
            let _ = SetForegroundWindow(window);
        }
    }

    /// Finds the main window of another running copy: a top-level window
    /// with our title that belongs to a process with our executable name.
    /// The title alone is not enough: an Explorer window showing the
    /// install folder is also titled "zapret2".
    fn find_other_instance() -> Option<(HWND, u32)> {
        let own_pid = unsafe { GetCurrentProcessId() };
        let own_name = exe_name(own_pid)?;
        let mut after = HWND::default();
        loop {
            let found = unsafe {
                FindWindowExW(HWND::default(), after, PCWSTR::null(), w!("zapret2"))
            }
            .ok()
            .filter(|hwnd| !hwnd.is_invalid())?;
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(found, Some(&mut pid)) };
            if pid != 0 && pid != own_pid && exe_name(pid).is_some_and(|name| name == own_name) {
                return Some((found, pid));
            }
            after = found;
        }
    }

    /// Lowercased executable file name of a process.
    fn exe_name(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(handle);
            ok.ok()?;
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let name = path.rsplit(['\\', '/']).next()?.to_lowercase();
            (!name.is_empty()).then_some(name)
        }
    }

    /// True when the process ends within `timeout`. A process that cannot
    /// be opened is treated as alive.
    fn exited_within(pid: u32, timeout: Duration) -> bool {
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
                return false;
            };
            let state = WaitForSingleObject(handle, timeout.as_millis() as u32);
            let _ = CloseHandle(handle);
            state == WAIT_OBJECT_0
        }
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
