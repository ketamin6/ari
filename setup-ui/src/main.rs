#![windows_subsystem = "windows"]

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::windows::WindowExtWindows,
    window::WindowBuilder,
};
use wry::{http::Request, WebViewBuilder, WebViewBuilderExtWindows};

const PAGE: &str = include_str!("../ui/setup.html");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const UNINSTALL: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\ari";
const NO_WINDOW: u32 = 0x0800_0000;

enum Step {
    Pick,
    Install(String),
}

fn default_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("Programs").join("ari"))
        .unwrap_or_else(|| PathBuf::from(r"C:\ari"))
}

/// Уже установленный ari: папка и версия из записи «Приложения».
fn installed() -> Option<(PathBuf, String)> {
    let dir = PathBuf::from(reg_sz("InstallLocation")?);
    if !dir.join("ari.exe").exists() {
        return None;
    }
    Some((dir, reg_sz("DisplayVersion").unwrap_or_default()))
}

fn reg_sz(name: &str) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let key = HSTRING::from(UNINSTALL.trim_start_matches(r"HKCU\"));
    let value = HSTRING::from(name);
    let mut buffer = [0u16; 512];
    let mut size = (buffer.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &value,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

fn main() -> wry::Result<()> {
    // ari-setup распаковывает файлы ari во временную папку и передаёт путь сюда
    let mut args = std::env::args().skip(1);
    let Some(payload) = args.next().map(PathBuf::from) else {
        return Ok(());
    };
    // тихая установка без окна: ari-setup-ui.exe <файлы> --silent [куда]
    if args.next().as_deref() == Some("--silent") {
        let dir = args.next().map(PathBuf::from).unwrap_or_else(default_dir);
        if let Err(err) = install(&dir, &payload, true) {
            message_box(&err);
            std::process::exit(1);
        }
        return Ok(());
    }
    let event_loop = EventLoopBuilder::<Step>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // есть установка — не ставим вторую копию, а обновляем её же на месте
    let existing = installed();
    let (target, mode) = match &existing {
        Some((dir, _)) => (dir.display().to_string(), "update"),
        None => (default_dir().display().to_string(), "install"),
    };

    let title = if mode == "update" {
        "ari - обновление"
    } else {
        "ari - установка"
    };
    let window = WindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(480.0, 560.0))
        .with_resizable(false)
        .with_background_color((0x15, 0x0e, 0x1c, 0xff))
        .build(&event_loop)
        .unwrap();

    let ipc_proxy = proxy.clone();
    let handler = move |request: Request<String>| {
        let body = request.body().as_str();
        let step = if body == "pick" {
            Step::Pick
        } else if let Some(dir) = body.strip_prefix("install ") {
            Step::Install(dir.trim().to_string())
        } else {
            return;
        };
        let _ = ipc_proxy.send_event(step);
    };

    let start = format!(
        "window.ARI_STATE = {{ mode: {mode:?}, version: {version:?}, old: {old:?}, path: {target:?}, default: {default:?} }};",
        version = VERSION,
        old = existing.as_ref().map(|(_, v)| v.as_str()).unwrap_or_default(),
        default = default_dir().display().to_string(),
    );
    let webview = match WebViewBuilder::new()
        .with_html(PAGE)
        .with_initialization_script(&start)
        .with_ipc_handler(handler)
        .with_default_context_menus(false)
        .build(&window)
    {
        Ok(webview) => webview,
        Err(err) => {
            message_box(&format!(
                "Не удалось открыть окно установки.\n{err}\n\nПоставьте Microsoft Edge WebView2 Runtime и запустите установщик снова."
            ));
            return Ok(());
        }
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(Step::Pick) => {
                if let Some(dir) = pick_folder(window.hwnd(), "Куда установить ari") {
                    let js = format!("window.ariPath && window.ariPath({:?})", dir.display().to_string());
                    let _ = webview.evaluate_script(&js);
                }
            }
            Event::UserEvent(Step::Install(dir)) => match install(Path::new(&dir), &payload, false) {
                Ok(_) => *control_flow = ControlFlow::Exit,
                Err(err) => {
                    let js = format!("window.ariError && window.ariError({err:?})");
                    let _ = webview.evaluate_script(&js);
                    // ошибку видно всегда: в окне она мелкая и её легко пропустить
                    message_box(&err);
                }
            },
            _ => {}
        }
    })
}

/// Копирует файлы ari в выбранную папку, пишет запись в «Приложения»
/// и запускает установленный браузер.
fn install(dir: &Path, src: &Path, wait: bool) -> Result<(), String> {
    let exe = dir.join("ari.exe");
    // свежая копия: первый запуск встречает мастером выбора темы; обновление
    // мастер не показывает — настройки пользователя уже есть
    let fresh = !exe.exists();
    // обновление поверх запущенного ari: в тихом режиме ждём, пока старый
    // процесс выйдет, и только потом заменяем файлы
    let mut waited = 0;
    while exe.exists() && std::fs::OpenOptions::new().write(true).open(&exe).is_err() {
        if !wait || waited >= 150 {
            return Err("ari сейчас запущен. Закройте его и нажмите «Установить» снова.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        waited += 1;
    }
    let mut copied = None;
    for attempt in 0..(if wait { 50 } else { 1 }) {
        match copy_tree(src, dir) {
            Ok(()) => {
                copied = Some(Ok(()));
                break;
            }
            Err(err) if attempt + 1 < 50 && wait => {
                copied = Some(Err(err));
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(err) => {
                copied = Some(Err(err));
                break;
            }
        }
    }
    copied
        .unwrap_or_else(|| Err(std::io::Error::other("copy failed")))
        .map_err(|err| format!("Не удалось скопировать файлы: {err}"))?;
    register_uninstall(dir).map_err(|err| format!("Файлы на месте, но Windows не записал удаление: {err}"))?;
    let mut command = Command::new(&exe);
    if fresh {
        command.arg("--welcome");
    }
    command
        .current_dir(dir)
        .spawn()
        .map_err(|err| format!("Файлы на месте, но ari не запустился: {err}"))?;
    Ok(())
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

/// Запись в списке установленных программ: кнопка «Удалить» запускает ari.exe --uninstall.
fn register_uninstall(dir: &Path) -> std::io::Result<()> {
    let exe = dir.join("ari.exe").display().to_string();
    let values = [
        ("DisplayName", "ari".to_string()),
        ("DisplayVersion", VERSION.to_string()),
        ("Publisher", "ari".to_string()),
        ("DisplayIcon", exe.clone()),
        ("InstallLocation", dir.display().to_string()),
        ("UninstallString", format!("\"{exe}\" --uninstall")),
    ];
    for (name, value) in values {
        let out = Command::new("reg.exe")
            .args(["add", UNINSTALL, "/v", name, "/d", &value, "/f"])
            .creation_flags(NO_WINDOW)
            .output()?;
        if !out.status.success() {
            return Err(std::io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
    }
    Ok(())
}

fn pick_folder(hwnd: isize, title: &str) -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHBrowseForFolderW, SHGetPathFromIDListW, BROWSEINFOW};

    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let info = BROWSEINFOW {
        hwndOwner: HWND(hwnd as *mut _),
        lpszTitle: PCWSTR(title.as_ptr()),
        ulFlags: 0x0040, // BIF_NEWDIALOGSTYLE
        ..Default::default()
    };
    let pidl = unsafe { SHBrowseForFolderW(&info) };
    if pidl.is_null() {
        return None;
    }
    let mut buffer = [0u16; 260];
    let ok = unsafe { SHGetPathFromIDListW(pidl, &mut buffer) };
    unsafe {
        CoTaskMemFree(Some(pidl as *const _));
    }
    if !ok.as_bool() {
        return None;
    }
    let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
}

fn message_box(text: &str) {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let text = HSTRING::from(text);
    let title = HSTRING::from("ari - установка");
    unsafe {
        MessageBoxW(Some(HWND::default()), &text, &title, MB_OK | MB_ICONERROR);
    }
}
