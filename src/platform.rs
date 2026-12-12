//! Windows-specific bits: window flags, screen metrics, wallpaper settings, config folder.

use std::path::PathBuf;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::platform::windows::WindowExtWindows;
use slint::winit_030::winit::window::{Window, WindowLevel};
use slint::winit_030::WinitWindowAccessor;
use slint::ComponentHandle;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, RECT, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, GetSystemMetrics, GetWindowRect, SetForegroundWindow,
    SystemParametersInfoW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETDESKWALLPAPER,
    SPI_GETWORKAREA,
};

use crate::glass::{Capture, Fit, Wallpaper};
use crate::App;

#[derive(Clone, Copy)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Once the native window exists: keep it on the desktop layer, off the taskbar,
/// and stop Windows from rounding or outlining it (we draw our own corners).
/// Then hands the real scale factor to `on_ready`.
pub fn setup(ui: &App, on_ready: impl FnOnce(f32) + 'static) {
    let weak = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(window) = ui.window().winit_window().await else { return };
        configure(&ui, &window);
        on_ready(ui.window().scale_factor());
    });
}

fn configure(ui: &App, window: &Window) {
    window.set_skip_taskbar(true);
    window.set_window_level(WindowLevel::AlwaysOnBottom);

    let Some(hwnd) = hwnd(ui) else { return };
    unsafe {
        let corner = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        let no_border: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &no_border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn hwnd(ui: &App) -> Option<HWND> {
    let handle = ui.window().window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

/// Brings the window above other windows and gives it keyboard focus.
pub fn raise(ui: &App) {
    ui.window().with_winit_window(|w| {
        w.set_window_level(WindowLevel::Normal);
        w.focus_window();
    });
    if let Some(hwnd) = hwnd(ui) {
        unsafe { SetForegroundWindow(hwnd) };
    }
}

/// Sends the window back to the desktop layer.
pub fn lower(ui: &App) {
    ui.window().with_winit_window(|w| w.set_window_level(WindowLevel::AlwaysOnBottom));
}

pub fn is_foreground(ui: &App) -> bool {
    hwnd(ui).is_some_and(|h| unsafe { GetForegroundWindow() } == h)
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "GlassTodo";

pub fn autostart_enabled() -> bool {
    reg_string(RUN_KEY, RUN_VALUE).is_some()
}

/// Adds or removes the app from the user's startup programs. Returns the new state.
pub fn set_autostart(on: bool) -> bool {
    let key = to_wide(RUN_KEY);
    let name = to_wide(RUN_VALUE);
    if on {
        let Ok(exe) = std::env::current_exe() else { return false };
        let data = to_wide(&format!("\"{}\"", exe.display()));
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr() as *const _,
                (data.len() * 2) as u32,
            );
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
    }
    autostart_enabled()
}

/// Proof that this is the only running copy. A second copy asks this one to show itself.
pub struct Instance {
    show_request: HANDLE,
}

impl Instance {
    /// True once per time another copy was started.
    pub fn take_show_request(&self) -> bool {
        unsafe { WaitForSingleObject(self.show_request, 0) == WAIT_OBJECT_0 }
    }
}

/// None if another copy is already running; that copy has then been asked to show itself.
pub fn single_instance() -> Option<Instance> {
    let mutex_name = to_wide("Local\\GlassTodo.Instance");
    let event_name = to_wide("Local\\GlassTodo.Show");
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
            if !event.is_null() {
                SetEvent(event);
            }
            return None;
        }
        // the mutex handle is kept open for the life of the process
        let show_request = CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr());
        Some(Instance { show_request })
    }
}

pub fn open_folder(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer").arg(path).spawn();
}

/// The primary monitor's work area (screen minus taskbar), in physical pixels.
pub fn work_area() -> Rect {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as *mut _, 0) };
    if ok != 0 {
        Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    } else {
        let (w, h) = screen_size();
        Rect { left: 0, top: 0, right: w as i32, bottom: h as i32 }
    }
}

/// Screenshots the desktop layer (wallpaper and icons, without any windows on top,
/// including ours) and passes it to `f`. None if Windows would not render it.
pub fn capture_desktop<R>(f: impl FnOnce(&Capture) -> R) -> Option<R> {
    const PW_RENDERFULLCONTENT: u32 = 2;
    unsafe {
        let class = to_wide("Progman");
        let desktop = FindWindowW(class.as_ptr(), std::ptr::null());
        if desktop.is_null() {
            return None;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(desktop, &mut r) == 0 {
            return None;
        }
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return None;
        }

        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h; // top-down
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB as _;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        ReleaseDC(std::ptr::null_mut(), screen);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(mem);
            return None;
        }

        let old = SelectObject(mem, bitmap);
        let ok = PrintWindow(desktop, mem, PW_RENDERFULLCONTENT) != 0;
        GdiFlush();
        let result = if ok {
            let capture = Capture {
                left: r.left,
                top: r.top,
                width: w as u32,
                height: h as u32,
                bgra: std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize),
            };
            if capture.looks_empty() { None } else { Some(f(&capture)) }
        } else {
            None
        };
        SelectObject(mem, old);
        DeleteObject(bitmap);
        DeleteDC(mem);
        result
    }
}

/// Primary monitor size in physical pixels.
pub fn screen_size() -> (u32, u32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN).max(1) as u32, GetSystemMetrics(SM_CYSCREEN).max(1) as u32) }
}

/// Scale factor of the primary monitor, usable before the window exists.
pub fn system_scale() -> f32 {
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

pub fn wallpaper() -> Wallpaper {
    let mut buf = [0u16; 1024];
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, buf.as_mut_ptr() as *mut _, 0)
    };
    let mut path = if ok != 0 { PathBuf::from(from_wide(&buf)) } else { PathBuf::new() };
    if path.as_os_str().is_empty() || !path.is_file() {
        // Windows keeps its own copy of the current wallpaper here
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let cached = PathBuf::from(appdata).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
            if cached.is_file() {
                path = cached;
            }
        }
    }

    let style = reg_string(r"Control Panel\Desktop", "WallpaperStyle").unwrap_or_default();
    let tile = reg_string(r"Control Panel\Desktop", "TileWallpaper").unwrap_or_default();
    let fit = match (style.trim(), tile.trim()) {
        ("0", "1") => Fit::Tile,
        ("0", _) => Fit::Center,
        ("2", _) => Fit::Stretch,
        ("6", _) => Fit::Fit,
        _ => Fit::Fill, // 10 = fill, 22 = span (treated as fill on one monitor)
    };

    let background = reg_string(r"Control Panel\Colors", "Background")
        .and_then(|s| {
            let v: Vec<u8> = s.split_whitespace().filter_map(|p| p.parse().ok()).collect();
            (v.len() == 3).then(|| [v[0], v[1], v[2]])
        })
        .unwrap_or([0, 0, 0]);

    Wallpaper { path, fit, background }
}

/// Changes whenever the wallpaper, its layout or the screen size changes.
pub fn wallpaper_signature() -> String {
    let wp = wallpaper();
    let modified = std::fs::metadata(&wp.path).and_then(|m| m.modified()).ok();
    format!("{:?}|{:?}|{:?}|{:?}|{:?}", wp.path, wp.fit, wp.background, modified, screen_size())
}

/// %APPDATA%\glass-todo
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("glass-todo"))
}

fn reg_string(subkey: &str, value: &str) -> Option<String> {
    let subkey = to_wide(subkey);
    let value = to_wide(value);
    let mut buf = [0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut size,
        )
    };
    (rc == 0).then(|| from_wide(&buf))
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}
