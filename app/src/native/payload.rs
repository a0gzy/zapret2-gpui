//! Embedded engine payload of the single-file build.
//!
//! `scripts/build_dist.ps1` zips zapret2-svc.exe, bin/, lists/ and
//! strategies/ and embeds the archive into zapret2-egui.exe. On start the
//! app unpacks it next to itself when the files are missing or belong to
//! another version. Product files are refreshed; user data (the working
//! lists) is only ever added, never overwritten.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.zip"));
const MARKER: &str = ".payload-version";

static NOTICE: OnceLock<Result<String, String>> = OnceLock::new();

/// Result of the startup unpack for the UI: a success or error message.
pub fn startup_notice() -> Option<Result<String, String>> {
    NOTICE.get().cloned()
}

pub fn embedded() -> bool {
    !PAYLOAD.is_empty()
}

/// Unpacks the payload when needed. Runs before the UI starts.
pub fn ensure_unpacked(runtime: &tokio::runtime::Runtime) {
    if !embedded() {
        return;
    }
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return;
    };
    let version = env!("CARGO_PKG_VERSION");
    let marker = dir.join("bin").join(MARKER);
    let current = std::fs::read_to_string(&marker).unwrap_or_default();
    if current.trim() == version && dir.join("bin").join("winws2.exe").is_file() {
        return;
    }

    // A running service locks zapret2-svc.exe and the engine: stop it
    // before replacing files of another version.
    runtime.block_on(stop_service());

    let result = unpack(&dir).map(|count| {
        let _ = std::fs::write(&marker, version);
        if current.trim().is_empty() {
            format!("Файлы движка распакованы рядом с программой ({count} файлов): {}", dir.display())
        } else {
            format!("Файлы движка обновлены до версии {version}")
        }
    });
    let _ = NOTICE.set(result);
}

async fn stop_service() {
    let Ok(client) = crate::svc_client::SvcClient::connect().await else {
        return;
    };
    let _ = tokio::time::timeout(Duration::from_secs(4), client.shutdown()).await;
    for _ in 0..30 {
        if !crate::svc_client::svc_is_alive().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// User data: present files are never overwritten.
fn is_user_data(relative: &Path) -> bool {
    let mut parts = relative.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    match (parts.next().as_deref(), parts.next().as_deref()) {
        (Some("lists"), _) => true,
        (Some("bin"), Some("lists")) => true,
        _ => false,
    }
}

fn unpack(dir: &Path) -> Result<usize, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(PAYLOAD))
        .map_err(|e| format!("Встроенный архив повреждён: {e}"))?;
    let mut written = 0;
    let mut failed: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Встроенный архив повреждён: {e}"))?;
        // enclosed_name rejects absolute paths and `..` escapes.
        let Some(relative) = entry.enclosed_name() else {
            continue;
        };
        let target: PathBuf = dir.join(&relative);
        if entry.is_dir() {
            let _ = std::fs::create_dir_all(&target);
            continue;
        }
        if is_user_data(&relative) && target.exists() {
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut data = Vec::with_capacity(entry.size() as usize);
        if let Err(error) = entry.read_to_end(&mut data) {
            failed.push(format!("{}: {error}", relative.display()));
            continue;
        }
        match std::fs::write(&target, &data) {
            Ok(()) => written += 1,
            Err(error) => failed.push(format!("{}: {error}", relative.display())),
        }
    }
    if failed.is_empty() {
        Ok(written)
    } else {
        Err(format!(
            "Не удалось распаковать часть файлов движка ({}). Закройте другие копии программы и запустите её снова. Первые ошибки: {}",
            failed.len(),
            failed.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
        ))
    }
}
