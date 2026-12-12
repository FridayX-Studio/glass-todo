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

/// The app icon (assets/tray.png, 32×32), made by assets/make_icon.py.
fn make_icon() -> Option<Icon> {
    let img = image::load_from_memory(include_bytes!("../assets/tray.png")).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}
