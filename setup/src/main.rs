#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::process::Command;

const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const LOADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/loader.dll"));
const UI: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ui.exe"));

fn main() {
    let Some(dir) = unpack() else {
        error("Не удалось подготовить установку. Проверьте, что на диске есть место, и запустите ari-setup снова.");
        return;
    };
    let app = dir.join("app");
    let _ = Command::new(dir.join("ari-setup-ui.exe"))
        .arg(&app)
        .args(std::env::args().skip(1))
        .status();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Раскладывает себя во временную папку: рядом с окном установки должна
/// лежать WebView2Loader.dll, иначе Windows не запустит процесс.
fn unpack() -> Option<PathBuf> {
    let dir = std::env::temp_dir()
        .join("ari-setup")
        .join(std::process::id().to_string());
    let app = dir.join("app");
    std::fs::create_dir_all(&app).ok()?;
    std::fs::write(dir.join("WebView2Loader.dll"), LOADER).ok()?;
    std::fs::write(dir.join("ari-setup-ui.exe"), UI).ok()?;

    let mut at = 0usize;
    while at + 2 <= PAYLOAD.len() {
        let len = u16::from_le_bytes([PAYLOAD[at], PAYLOAD[at + 1]]) as usize;
        at += 2;
        let name = String::from_utf8_lossy(PAYLOAD.get(at..at + len)?).replace('\\', "/");
        at += len;
        let size = u32::from_le_bytes(PAYLOAD.get(at..at + 4)?.try_into().ok()?) as usize;
        at += 4;
        let data = PAYLOAD.get(at..at + size)?;
        at += size;
        // имена готовит build.rs; защита от «..» — на случай подмены payload
        if name.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
            return None;
        }
        let target = app.join(&name);
        std::fs::create_dir_all(target.parent()?).ok()?;
        std::fs::write(target, data).ok()?;
    }
    Some(dir)
}

fn error(text: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    unsafe {
        MessageBoxW(0, wide(text).as_ptr(), wide("ari - установка").as_ptr(), 0x10);
    }
}
