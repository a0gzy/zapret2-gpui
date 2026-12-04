#![allow(unused_imports)]
pub mod autostart;
pub mod app_split;
pub mod conflicts;
pub mod custom_profiles;
pub mod deelevate;
pub mod dns;
pub mod doctor;
pub mod job_object;
pub mod lists;
pub mod privileges;
pub mod process;
pub mod settings;
pub mod smart_hosts;
pub mod updater;
pub mod windivert;

pub use autostart::{is_autostart_enabled, set_autostart};
pub use conflicts::{resolve_all_conflicts, resolve_all_conflicts_excluding, scan_conflicts, scan_conflicts_excluding, ConflictItem};
pub use custom_profiles::{delete_custom_profile, load_custom_profiles, parse_command_line_args, save_custom_profile};
pub use job_object::{JobObject, JobObjectError};
pub use privileges::{ensure_elevated, is_elevated, relaunch_elevated, PrivilegeError};
pub use process::{
    cleanup_windivert_driver, discover_strategies, kill_stray_svc_processes,
    kill_stray_winws2_processes, resolve_binaries, spawn_winws2, stop_winws2_gracefully,
    LuaStrategy, ProcessError, SupervisedProcess, ZapretBinaries,
};

/// Returns the absolute path of a Windows system binary (L-3 hardening).
///
/// System tools are resolved via `%SystemRoot%\\System32` instead of PATH: a
/// writable directory earlier in PATH could otherwise shadow e.g. `schtasks.exe`
/// with an attacker-controlled executable running with our privileges.
pub fn system32(binary: &str) -> std::path::PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    std::path::PathBuf::from(root).join("System32").join(binary)
}

/// Opens a file or a folder the way a double click in Explorer does: a
/// folder in a window, a file in the program registered for its type.
/// Explorer lives in `%SystemRoot%`, not in System32, and it starts the
/// program with the user's normal rights even when we are elevated.
#[allow(dead_code)]
pub fn open_in_shell(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    std::process::Command::new(std::path::PathBuf::from(root).join("explorer.exe"))
        .arg(path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Не удалось открыть {}: {e}", path.display()))
}
