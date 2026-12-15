//! Иконка ari: шар рисуется в Rust из цветов темы и ставится окну,
//! панели задач и ярлыкам («Пуск», рабочий стол). Интерфейс только
//! показывает результат, источник истины здесь.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{BOOL, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    HGDIOBJ,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READWRITE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, SendMessageW, HICON, ICONINFO, ICON_BIG, ICON_SMALL,
    WM_SETICON,
};

#[derive(Clone, Copy, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Rgb(lerp(a.0, b.0), lerp(a.1, b.1), lerp(a.2, b.2))
}

// пиксель шара: нормализованные координаты -1..1, цвет и прозрачность
fn orb_pixel(nx: f32, ny: f32, colors: [Rgb; 3], edge: f32) -> (Rgb, f32) {
    let d2 = nx * nx + ny * ny;
    if d2 >= 1.0 {
        return (Rgb(0, 0, 0), 0.0);
    }
    let d = d2.sqrt();
    let alpha = ((1.0 - d) * edge).clamp(0.0, 1.0);
    let z = (1.0 - d2).sqrt();
    // диагональный переход: розовый -> сиреневый -> голубой
    let t = (nx * 0.45 + ny * 0.55 + 0.55).clamp(0.0, 1.0);
    let base = if t < 0.5 {
        mix(colors[0], colors[1], t * 2.0)
    } else {
        mix(colors[1], colors[2], (t - 0.5) * 2.0)
    };
    // только объём: без белого блика в углу, его просили убрать
    let shade = 0.62 + 0.5 * z;
    let channel = |value: u8| (value as f32 * shade).min(255.0) as u8;
    (Rgb(channel(base.0), channel(base.1), channel(base.2)), alpha)
}

/// Пиксели шара RGBA (сверху вниз) для иконки size×size.
pub fn orb_rgba(size: u32, colors: [Rgb; 3]) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let n = size as f32;
    let edge = (n * 0.7).max(1.0);
    for y in 0..size {
        for x in 0..size {
            let nx = (x as f32 + 0.5) / n * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / n * 2.0 - 1.0;
            let (rgb, alpha) = orb_pixel(nx, ny, colors, edge);
            let i = ((y * size + x) * 4) as usize;
            out[i] = rgb.0;
            out[i + 1] = rgb.1;
            out[i + 2] = rgb.2;
            out[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    out
}

// Белый жемчужный шар «эко»: свет сверху-слева, мягкая тень снизу и
// слабое сияние вокруг. Плоские пиксели, без анимации и блика.
fn eco_pixel(nx: f32, ny: f32, edge: f32) -> (Rgb, f32) {
    const R: f32 = 0.84;
    let d = (nx * nx + ny * ny).sqrt();
    if d > 1.0 {
        return (Rgb(255, 255, 255), 0.0);
    }
    if d > R {
        // сияние: гаснет от края шара к краю иконки
        let t = (1.0 - (d - R) / (1.0 - R)).clamp(0.0, 1.0);
        return (Rgb(255, 255, 255), 0.22 * t * t);
    }
    // объём: чем дальше от источника света, тем темнее
    let lx = nx + 0.30;
    let ly = ny + 0.34;
    let light = (lx * lx + ly * ly).sqrt();
    let mut v = 255.0 - 30.0 * (light / 1.35).clamp(0.0, 1.0).powf(1.4);
    // нижняя часть в тени, край чуть темнее: шар не сливается с сиянием
    v -= 16.0 * ((ny + 0.15) / 1.1).clamp(0.0, 1.0);
    v -= 6.0 * (d / R).powi(6);
    let alpha = ((R - d) * edge + 0.5).clamp(0.0, 1.0);
    let c = v.clamp(0.0, 255.0) as u8;
    (Rgb(c, c, c), alpha)
}

fn eco_rgba(size: u32) -> Vec<u8> {
    // рисуем в 4 раза крупнее и усредняем: у мелких иконок край остаётся
    // круглым и мягким, без ступенек
    const SS: u32 = 4;
    let big = size * SS;
    let n = big as f32;
    let edge = (n * 0.7).max(1.0);
    let mut acc = vec![0f32; (size * size * 4) as usize];
    for y in 0..big {
        for x in 0..big {
            let nx = (x as f32 + 0.5) / n * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / n * 2.0 - 1.0;
            let (rgb, alpha) = eco_pixel(nx, ny, edge);
            let i = (((y / SS) * size + x / SS) * 4) as usize;
            // копим с предумножением: на прозрачном крае нет тёмной каймы
            acc[i] += rgb.0 as f32 * alpha;
            acc[i + 1] += rgb.1 as f32 * alpha;
            acc[i + 2] += rgb.2 as f32 * alpha;
            acc[i + 3] += alpha;
        }
    }
    let samples = (SS * SS) as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    for p in 0..(size * size) as usize {
        let i = p * 4;
        let a = acc[i + 3];
        if a <= 0.0 {
            continue;
        }
        out[i] = (acc[i] / a).round() as u8;
        out[i + 1] = (acc[i + 1] / a).round() as u8;
        out[i + 2] = (acc[i + 2] / a).round() as u8;
        out[i + 3] = (a / samples * 255.0).round() as u8;
    }
    out
}

/// Что рисовать в иконке: цветной шар темы или белый логотип «эко».
#[derive(Clone, Copy)]
pub enum Logo {
    Orb([Rgb; 3]),
    Eco,
}

fn logo_rgba(size: u32, logo: Logo) -> Vec<u8> {
    match logo {
        Logo::Orb(colors) => orb_rgba(size, colors),
        Logo::Eco => eco_rgba(size),
    }
}

// HICON из пикселей: цветной DIB с предумноженной альфой + маска
fn make_icon(size: u32, logo: Logo) -> Option<HICON> {
    let rgba = logo_rgba(size, logo);
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: size as i32,
        biHeight: size as i32,
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    unsafe {
        let color =
            CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        // DIB снизу вверх, BGRA, альфа предумножена
        let pixels = bits as *mut u8;
        for y in 0..size {
            for x in 0..size {
                let src = ((y * size + x) * 4) as usize;
                let dst = (((size - 1 - y) * size + x) * 4) as usize;
                let a = rgba[src + 3] as u32;
                let premul = |c: u8| (c as u32 * a / 255) as u8;
                *pixels.add(dst) = premul(rgba[src + 2]);
                *pixels.add(dst + 1) = premul(rgba[src + 1]);
                *pixels.add(dst + 2) = premul(rgba[src]);
                *pixels.add(dst + 3) = a as u8;
            }
        }
        // маска: бит 1 = прозрачно; строки выровнены по WORD
        let row = ((size + 15) / 16 * 2) as usize;
        let mut mask = vec![0u8; row * size as usize];
        for y in 0..size {
            for x in 0..size {
                let a = rgba[((y * size + x) * 4 + 3) as usize];
                if a == 0 {
                    let my = (size - 1 - y) as usize;
                    mask[my * row + (x / 8) as usize] |= 0x80 >> (x % 8);
                }
            }
        }
        let hbm_mask =
            CreateBitmap(size as i32, size as i32, 1, 1, Some(mask.as_ptr() as *const c_void));
        let icon_info = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&icon_info).ok();
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(hbm_mask.0));
        icon
    }
}

pub struct WindowIcon {
    big: HICON,
    small: HICON,
}

/// Поставить окну иконку темы; прежнюю аккуратно освободить.
pub fn apply_window_icon(hwnd: isize, logo: Logo, current: &mut Option<WindowIcon>) {
    let (Some(big), Some(small)) = (make_icon(32, logo), make_icon(16, logo)) else {
        return;
    };
    unsafe {
        let hwnd = HWND(hwnd as *mut c_void);
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(big.0 as isize)),
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small.0 as isize)),
        );
    }
    if let Some(old) = current.replace(WindowIcon { big, small }) {
        unsafe {
            let _ = DestroyIcon(old.big);
            let _ = DestroyIcon(old.small);
        }
    }
}

// одна картинка ICO: BITMAPINFOHEADER + XOR (BGRA) + AND маска, снизу вверх
fn ico_image(size: u32, logo: Logo) -> Vec<u8> {
    let rgba = logo_rgba(size, logo);
    let xor_row = (size * 4) as usize;
    let and_row = ((size + 31) / 32 * 4) as usize;
    let mut out = Vec::with_capacity(40 + xor_row * size as usize + and_row * size as usize);
    let header = BITMAPINFOHEADER {
        biSize: 40,
        biWidth: size as i32,
        // в ICO высота двойная: XOR + AND
        biHeight: (size * 2) as i32,
        biPlanes: 1,
        biBitCount: 32,
        biSizeImage: (xor_row * size as usize) as u32,
        ..Default::default()
    };
    let raw = unsafe {
        std::slice::from_raw_parts(
            (&header as *const BITMAPINFOHEADER) as *const u8,
            std::mem::size_of::<BITMAPINFOHEADER>(),
        )
    };
    out.extend_from_slice(raw);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    for y in (0..size).rev() {
        let mut row = vec![0u8; and_row];
        for x in 0..size {
            if rgba[((y * size + x) * 4 + 3) as usize] == 0 {
                row[(x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

/// Записать .ico темы (16, 32, 48, 256) на диск.
pub fn write_ico(path: &Path, logo: Logo) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // 24 и 20 — родные размеры панели задач и её масштабов: без растяжения
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let images: Vec<Vec<u8>> = sizes.iter().map(|&size| ico_image(size, logo)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (size, image) in sizes.iter().zip(&images) {
        out.push(if *size >= 256 { 0 } else { *size as u8 });
        out.push(if *size >= 256 { 0 } else { *size as u8 });
        out.push(0);
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(image.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += image.len();
    }
    for image in &images {
        out.extend_from_slice(image);
    }
    let result = std::fs::write(path, out);
    if result.is_ok() {
        notify_shell(path);
    }
    result
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

// Explorer и панель задач держат иконки в кэше: после перезаписи файла
// просим оболочку перечитать его, иначе ярлык остаётся со старым логотипом
#[link(name = "shell32")]
extern "system" {
    fn SHChangeNotify(event: i32, flags: u32, item1: *const c_void, item2: *const c_void);
}

fn notify_shell(path: &Path) {
    const SHCNE_UPDATEITEM: i32 = 0x0000_2000;
    const SHCNF_PATHW: u32 = 0x0005;
    let w = wide(path);
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEITEM,
            SHCNF_PATHW,
            w.as_ptr() as *const c_void,
            std::ptr::null(),
        );
    }
}

// Панель задач и Проводник держат значки ярлыков в отдельном кэше: после
// смены темы закреплённый ярлык иначе показывает старый шар до перезапуска
// Explorer. ie4uinit сбрасывает этот кэш, SHChangeNotify — кэш оболочки.
fn refresh_shell_icons() {
    unsafe {
        // SHCNE_ASSOCCHANGED + SHCNF_FLUSH
        SHChangeNotify(0x0800_0000, 0x1000, std::ptr::null(), std::ptr::null());
    }
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("ie4uinit.exe")
        .arg("-show")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn();
}

fn collect_links(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        // file_type не идёт по ссылкам: не зациклимся на junction-петле
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            collect_links(&path, out);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            out.push(path);
        }
    }
}

// ярлык ведёт на наш exe и ещё не носит нужную иконку? тогда обновить
unsafe fn update_one(lnk: &Path, exe: &Path, icon: &Path) -> bool {
    let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else {
        return false;
    };
    let Ok(file) = link.cast::<IPersistFile>() else {
        return false;
    };
    let lnk_w = wide(lnk);
    if file.Load(PCWSTR(lnk_w.as_ptr()), STGM_READWRITE).is_err() {
        return false;
    }
    let mut target = [0u16; 1024];
    if link.GetPath(&mut target, std::ptr::null_mut(), 0).is_err() {
        return false;
    }
    let end = target.iter().position(|&c| c == 0).unwrap_or(0);
    let target = String::from_utf16_lossy(&target[..end]);
    if !target.eq_ignore_ascii_case(&exe.to_string_lossy()) {
        return false;
    }
    let mut icon_buf = [0u16; 1024];
    let mut index = 0i32;
    if link.GetIconLocation(&mut icon_buf, &mut index).is_ok() {
        let end = icon_buf.iter().position(|&c| c == 0).unwrap_or(0);
        let current = String::from_utf16_lossy(&icon_buf[..end]);
        if current.eq_ignore_ascii_case(&icon.to_string_lossy()) {
            return false;
        }
    }
    let icon_w = wide(icon);
    if link.SetIconLocation(PCWSTR(icon_w.as_ptr()), 0).is_err() {
        return false;
    }
    file.Save(PCWSTR(lnk_w.as_ptr()), true).is_ok()
}

// путь системной папки (рабочий стол и «Загрузки» могут быть в OneDrive)
#[cfg(windows)]
pub fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()? };
    let text = unsafe { path.to_string().ok()? };
    unsafe {
        CoTaskMemFree(Some(path.0 as *const _));
    }
    Some(PathBuf::from(text))
}

/// Обновить иконку всех ярлыков, которые ведут на наш exe. Возвращает число
/// изменённых ярлыков.
pub fn update_shortcuts(exe: &Path, icon: &Path) -> usize {
    let mut roots = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let appdata = PathBuf::from(appdata);
        roots.push(appdata.join("Microsoft\\Windows\\Start Menu\\Programs"));
        // закреплённые на панели задач ярлыки лежат отдельно от «Пуска»
        roots.push(
            appdata.join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar"),
        );
    }
    // рабочий стол может быть перенаправлен (OneDrive): спрашиваем у системы
    if let Some(desktop) = known_folder(&windows::Win32::UI::Shell::FOLDERID_Desktop) {
        roots.push(desktop);
    }
    if let Some(public) = std::env::var_os("PUBLIC") {
        roots.push(PathBuf::from(public).join("Desktop"));
    }
    let mut links = Vec::new();
    for root in &roots {
        collect_links(root, &mut links);
    }
    if links.is_empty() {
        return 0;
    }
    let mut changed = 0;
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let initialized = hr.0 >= 0;
        for lnk in &links {
            if update_one(lnk, exe, icon) {
                notify_shell(lnk);
                changed += 1;
            }
        }
        if initialized {
            CoUninitialize();
        }
    }
    if changed > 0 {
        refresh_shell_icons();
    }
    changed
}
