//! Windows-specific window setup: system blur, rounded corners, desktop layer,
//! no taskbar button, and anchoring to the bottom-right corner of the work area.

use slint::winit_030::WinitWindowAccessor;
use slint::ComponentHandle;

use crate::App;

/// Logical width of the window; must match `width` in ui/app.slint.
const WIDTH: f32 = 320.0;
/// Logical gap between the window and the screen edge / taskbar.
const MARGIN: f32 = 12.0;

/// Runs once the native window exists.
pub fn setup(ui: &App) {
    let weak = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(window) = ui.window().winit_window().await else { return };
        imp::apply(&ui, &window);
        let height = ui.window().size().height as f32 / ui.window().scale_factor();
        place(&ui, height);
    });
}

/// Moves the window so its bottom-right corner sits MARGIN away from the work area's corner.
pub fn place(ui: &App, logical_height: f32) {
    let Some((right, bottom)) = imp::work_area_corner() else { return };
    let scale = ui.window().scale_factor();
    let x = right - ((WIDTH + MARGIN) * scale).round() as i32;
    let y = bottom - ((logical_height + MARGIN) * scale).round() as i32;
    ui.window().set_position(slint::PhysicalPosition::new(x, y));
}

#[cfg(windows)]
mod imp {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::winit::platform::windows::WindowExtWindows;
    use slint::winit_030::winit::window::{Theme, Window, WindowLevel};
    use slint::ComponentHandle;
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};

    use crate::{App, Style};

    pub fn apply(ui: &App, window: &Window) {
        let dark = matches!(window.theme(), Some(Theme::Dark));
        ui.global::<Style>().set_dark(dark);

        window.set_skip_taskbar(true);
        window.set_window_level(WindowLevel::AlwaysOnBottom);

        if let Some(hwnd) = hwnd(ui) {
            unsafe {
                let dark_flag: i32 = dark as i32;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                    &dark_flag as *const i32 as *const _,
                    std::mem::size_of::<i32>() as u32,
                );
                let corner = DWMWCP_ROUND;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                    &corner as *const _ as *const _,
                    std::mem::size_of_val(&corner) as u32,
                );
            }
        }

        let blurred = window_vibrancy::apply_acrylic(ui.window().window_handle(), None).is_ok();
        ui.global::<Style>().set_blur(blurred);
    }

    fn hwnd(ui: &App) -> Option<HWND> {
        let handle = ui.window().window_handle();
        match handle.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
            _ => None,
        }
    }

    /// Right and bottom edges of the primary monitor's work area (excludes the taskbar), in physical pixels.
    pub fn work_area_corner() -> Option<(i32, i32)> {
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rect as *mut RECT as *mut _, 0) };
        (ok != 0).then_some((rect.right, rect.bottom))
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::App;
    use slint::winit_030::winit::window::Window;

    pub fn apply(_ui: &App, _window: &Window) {}

    pub fn work_area_corner() -> Option<(i32, i32)> {
        None
    }
}
