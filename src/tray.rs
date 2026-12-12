//! Notification-area icon with a small menu.

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayAction {
    /// left click, or "显示 / 隐藏" in the menu
    Toggle,
    Settings,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    toggle: MenuId,
    settings: MenuId,
    quit: MenuId,
}

impl Tray {
    pub fn new() -> Option<Tray> {
        let menu = Menu::new();
        let toggle = MenuItem::new("显示 / 隐藏", true, None);
        let settings = MenuItem::new("设置", true, None);
        let quit = MenuItem::new("退出", true, None);
        menu.append(&toggle).ok()?;
        menu.append(&settings).ok()?;
        menu.append(&PredefinedMenuItem::separator()).ok()?;
        menu.append(&quit).ok()?;

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Glass Todo")
            .with_icon(make_icon()?)
            .build()
            .ok()?;
        Some(Tray {
            _icon: icon,
            toggle: toggle.id().clone(),
            settings: settings.id().clone(),
            quit: quit.id().clone(),
        })
    }

    /// Everything the user did with the tray icon since the last call.
    pub fn poll(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == self.toggle {
                actions.push(TrayAction::Toggle);
            } else if event.id == self.settings {
                actions.push(TrayAction::Settings);
            } else if event.id == self.quit {
                actions.push(TrayAction::Quit);
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                actions.push(TrayAction::Toggle);
            }
        }
        actions
    }
}

/// A 32×32 blue rounded square with a white check mark, drawn with anti-aliased distance fields.
fn make_icon() -> Option<Icon> {
    const N: u32 = 32;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    let check = [(9.0f32, 16.5f32), (14.0, 21.5), (23.5, 11.0)];
    for y in 0..N {
        for x in 0..N {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // rounded square, radius 8
            let qx = (px - 16.0).abs() - 7.0;
            let qy = (py - 16.0).abs() - 7.0;
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - 8.0;
            let alpha = (0.5 - outside).clamp(0.0, 1.0);
            // vertical gradient from light to deep blue
            let t = py / N as f32;
            let mut c = [90.0 + (10.0 - 90.0) * t, 200.0 + (132.0 - 200.0) * t, 250.0 + (255.0 - 250.0) * t];
            // check mark, 2.6 px wide
            let mut d = f32::MAX;
            for seg in check.windows(2) {
                d = d.min(segment_distance(px, py, seg[0], seg[1]));
            }
            let ink = (1.8 - d).clamp(0.0, 1.0);
            for v in c.iter_mut() {
                *v += (255.0 - *v) * ink;
            }
            rgba.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, (alpha * 255.0) as u8]);
        }
    }
    Icon::from_rgba(rgba, N, N).ok()
}

fn segment_distance(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (cx, cy) = (a.0 + dx * t, a.1 + dy * t);
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}
