//! One copy per session, the window handle, and the tray icon.
//!
//! The executable starts unelevated (gpui embeds an `asInvoker` manifest)
//! and elevates itself only when it becomes the running copy. That makes a
//! second launch cheap: it finds the running copy, asks it to show its
//! window and exits, with no UAC prompt.
//!
//! An unelevated process may not touch the window of an elevated one, so
//! the request travels through a named event that the running copy
//! creates with open access and waits on.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, HLOCAL, HWND,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenMutexW, SetEvent, WaitForSingleObject,
    EVENT_MODIFY_STATE, INFINITE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow,
    ASFW_ANY, SW_HIDE, SW_RESTORE, SW_SHOW,
};

use crate::backend::{Core, NoticeKind};

const MUTEX: PCWSTR = w!("Local\\zapret2-gpui-single-instance");
const SHOW_EVENT: PCWSTR = w!("Local\\zapret2-gpui-show-window");

static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);
static QUITTING: AtomicBool = AtomicBool::new(false);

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
            let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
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

fn main_window_visible() -> bool {
    hwnd().is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() })
}

/// True once the explicit Quit started: the window may really close.
pub fn quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

/// Whether some copy holds the single-instance mutex. A mutex made by an
/// elevated copy cannot be opened from an unelevated one; that refusal
/// also means "it exists".
fn copy_is_running() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, MUTEX) {
            Ok(handle) => {
                let _ = CloseHandle(handle);
                true
            }
            Err(_) => GetLastError() != ERROR_FILE_NOT_FOUND,
        }
    }
}

/// Asks an already running copy to show its window. True when the request
/// was delivered and this launch has nothing left to do.
///
/// Waits a little when a copy holds the mutex but is not listening yet
/// (it is still starting) or anymore (it is exiting).
pub fn hand_over_to_running_copy() -> bool {
    for _ in 0..15 {
        unsafe {
            if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, SHOW_EVENT) {
                // Lets the running copy take the foreground on our behalf.
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let sent = SetEvent(event).is_ok();
                let _ = CloseHandle(event);
                if sent {
                    return true;
                }
            }
        }
        if !copy_is_running() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// Makes this process the running copy: takes the mutex and starts
/// listening for show requests. `on_show` runs after the window was shown.
/// False when another copy won the race.
pub fn become_running_copy(on_show: impl Fn() + Send + 'static) -> bool {
    unsafe {
        match CreateMutexW(None, false, MUTEX) {
            // Kept open until the process exits.
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(handle);
                    return false;
                }
            }
            Err(_) => return false,
        }

        // Open to every local user: the only thing the event can do is
        // bring this window forward.
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let described = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:(A;;GA;;;WD)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .is_ok();
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let event = CreateEventW(
            described.then_some(&attributes as *const _),
            false,
            false,
            SHOW_EVENT,
        );
        if described {
            let _ = LocalFree(HLOCAL(descriptor.0));
        }
        if let Ok(event) = event {
            // The handle value crosses the thread as a plain integer.
            let event = event.0 as isize;
            std::thread::Builder::new()
                .name("show-window".into())
                .spawn(move || loop {
                    let handle = windows::Win32::Foundation::HANDLE(event as *mut _);
                    if WaitForSingleObject(handle, INFINITE) != WAIT_OBJECT_0 {
                        break;
                    }
                    show_main_window();
                    on_show();
                })
                .ok();
        }
    }
    true
}

/// Explicit quit: stop the bridge, the engine and the service, then end
/// the process. The window comes forward to show the progress.
pub fn request_quit(core: Arc<Core>, handle: &tokio::runtime::Handle) {
    if QUITTING.swap(true, Ordering::SeqCst) {
        return;
    }
    show_main_window();
    core.notify(NoticeKind::Info, "Останавливаем обход и службу…");
    handle.spawn(async move {
        core.shutdown().await;
        std::process::exit(0);
    });
}

/// Builds the tray icon. Its handlers run on the UI thread inside the
/// message loop, so they act directly instead of waiting for a frame.
pub fn create_tray(core: Arc<Core>, handle: tokio::runtime::Handle) -> Option<TrayIcon> {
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

    // Icon resource 1 of the executable (see gui.rc).
    let icon = tray_icon::Icon::from_resource(1, None).ok()?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("zapret2")
        .with_icon(icon)
        .build()
        .ok()?;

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
            }
        }
    }));

    MenuEvent::set_event_handler(Some(move |event: MenuEvent| match event.id.as_ref() {
        "open" => show_main_window(),
        "start" => {
            let core = core.clone();
            handle.spawn(async move {
                if let Err(error) = core.start(None).await {
                    core.notify(NoticeKind::Error, error);
                }
            });
        }
        "stop" => {
            let core = core.clone();
            handle.spawn(async move {
                if let Err(error) = core.stop().await {
                    core.notify(NoticeKind::Error, error);
                }
            });
        }
        "quit" => request_quit(core.clone(), &handle),
        _ => {}
    }));

    Some(tray)
}
