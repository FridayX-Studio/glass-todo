#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod glass;
mod platform;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use chrono::{Datelike, Local};
use slint::{ComponentHandle, Image, Model, ModelRc, PhysicalPosition, Timer, TimerMode, VecModel};

slint::include_modules!();

const WEEKDAYS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

/// Logical width of the window; must match `width` in ui/app.slint.
const WIDTH: f32 = 320.0;
/// Logical gap kept between a snapped window and the screen edge / taskbar.
const MARGIN: f32 = 12.0;
/// Logical distance from an edge within which a released window snaps to it.
const SNAP: f32 = 48.0;

/// Where the window is. The bottom edge is the anchor, so the list grows upwards.
struct Placement {
    x: i32,
    bottom: i32,
    logical_height: f32,
    scale: f32,
}

/// Owns the window position and the glass backdrop, and keeps the two in sync.
struct Shell {
    ui: slint::Weak<App>,
    place: RefCell<Placement>,
    backdrop: RefCell<glass::Backdrop>,
    wallpaper_sig: RefCell<String>,
    snap_anim: Timer,
    wallpaper_watch: Timer,
}

impl Shell {
    fn size(p: &Placement) -> (i32, i32) {
        ((WIDTH * p.scale).round() as i32, (p.logical_height * p.scale).round().max(1.0) as i32)
    }

    /// Clamps the window to the work area, moves it, and redraws the glass for its new spot.
    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut p = self.place.borrow_mut();
        let (w, h) = Self::size(&p);
        let wa = platform::work_area();
        p.x = p.x.clamp(wa.left, (wa.right - w).max(wa.left));
        p.bottom = p.bottom.clamp((wa.top + h).min(wa.bottom), wa.bottom);
        let y = p.bottom - h;
        ui.window().set_position(PhysicalPosition::new(p.x, y));
        let (pixels, dark) = self.backdrop.borrow().render(p.x, y, w as u32, h as u32, p.scale);
        ui.set_glass(Image::from_rgb8(pixels));
        ui.global::<Style>().set_dark(dark);
    }

    fn drag_by(&self, dx: f32, dy: f32) {
        self.snap_anim.stop();
        {
            let mut p = self.place.borrow_mut();
            p.x += (dx * p.scale).round() as i32;
            p.bottom += (dy * p.scale).round() as i32;
        }
        self.refresh();
    }

    /// On release: glide to the right / bottom edge if close to it, then remember the spot.
    fn drag_end(self: &Rc<Self>) {
        let (from, to) = {
            let p = self.place.borrow();
            let (w, _) = Self::size(&p);
            let wa = platform::work_area();
            let snap = (SNAP * p.scale) as i32;
            let margin = (MARGIN * p.scale).round() as i32;
            let mut to = (p.x, p.bottom);
            if wa.right - (p.x + w) < snap {
                to.0 = wa.right - w - margin;
            }
            if wa.bottom - p.bottom < snap {
                to.1 = wa.bottom - margin;
            }
            ((p.x, p.bottom), to)
        };
        save_position(to);
        if from == to {
            return;
        }

        const STEPS: u32 = 10;
        let step = Cell::new(0u32);
        let me: Weak<Shell> = Rc::downgrade(self);
        self.snap_anim.start(TimerMode::Repeated, Duration::from_millis(14), move || {
            let Some(me) = me.upgrade() else { return };
            let n = step.get() + 1;
            step.set(n);
            let t = n as f32 / STEPS as f32;
            let ease = 1.0 - (1.0 - t).powi(3);
            {
                let mut p = me.place.borrow_mut();
                p.x = from.0 + ((to.0 - from.0) as f32 * ease).round() as i32;
                p.bottom = from.1 + ((to.1 - from.1) as f32 * ease).round() as i32;
            }
            me.refresh();
            if n >= STEPS {
                me.snap_anim.stop();
            }
        });
    }

    /// Reloads the backdrop when the wallpaper or screen changes.
    fn check_wallpaper(&self) {
        let sig = platform::wallpaper_signature();
        if *self.wallpaper_sig.borrow() == sig {
            return;
        }
        *self.wallpaper_sig.borrow_mut() = sig;
        let (sw, sh) = platform::screen_size();
        *self.backdrop.borrow_mut() = glass::Backdrop::load(&platform::wallpaper(), sw, sh);
        self.refresh();
    }
}

fn position_file() -> Option<std::path::PathBuf> {
    platform::config_dir().map(|d| d.join("window.txt"))
}

fn load_position() -> Option<(i32, i32)> {
    let text = std::fs::read_to_string(position_file()?).ok()?;
    let mut it = text.split_whitespace().filter_map(|v| v.parse().ok());
    Some((it.next()?, it.next()?))
}

fn save_position((x, bottom): (i32, i32)) {
    if let Some(file) = position_file() {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, format!("{x} {bottom}"));
    }
}

fn item(text: &str, done: bool, sub: bool) -> TodoItem {
    TodoItem { text: text.into(), done, sub }
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = App::new()?;

    let now = Local::now();
    ui.set_date_text(format!("{}月{}日", now.month(), now.day()).into());
    ui.set_weekday_text(WEEKDAYS[now.weekday().num_days_from_monday() as usize].into());

    // Sample data for the prototype; reading and writing the Markdown files comes later.
    let models: Rc<[Rc<VecModel<TodoItem>>; 3]> = Rc::new([
        Rc::new(VecModel::from(vec![
            item("给房东转账", false, false),
            item("回复客户邮件", false, false),
        ])),
        Rc::new(VecModel::from(vec![
            item("写周报", false, false),
            item("收集本周数据", true, true),
            item("整理成表格", false, true),
            item("买牛奶", true, false),
        ])),
        Rc::new(VecModel::from(vec![item("每周跑步三次", false, false)])),
    ]);
    ui.set_urgent(ModelRc::from(models[0].clone()));
    ui.set_todo(ModelRc::from(models[1].clone()));
    ui.set_longterm(ModelRc::from(models[2].clone()));

    ui.on_toggle({
        let models = models.clone();
        move |cat, idx| toggle(&models[cat as usize], idx as usize)
    });
    ui.on_add({
        let models = models.clone();
        move |cat, text| {
            let text = text.trim();
            if !text.is_empty() {
                models[cat as usize].push(item(text, false, false));
            }
        }
    });

    // Window placement and glass.
    let scale = platform::system_scale();
    let wa = platform::work_area();
    let margin = (MARGIN * scale).round() as i32;
    let (x, bottom) = load_position()
        .unwrap_or((wa.right - (WIDTH * scale).round() as i32 - margin, wa.bottom - margin));
    let (sw, sh) = platform::screen_size();
    let shell = Rc::new(Shell {
        ui: ui.as_weak(),
        place: RefCell::new(Placement { x, bottom, logical_height: ui.get_content_height(), scale }),
        backdrop: RefCell::new(glass::Backdrop::load(&platform::wallpaper(), sw, sh)),
        wallpaper_sig: RefCell::new(platform::wallpaper_signature()),
        snap_anim: Timer::default(),
        wallpaper_watch: Timer::default(),
    });
    shell.refresh();

    ui.on_resized({
        let shell = shell.clone();
        move |height| {
            shell.place.borrow_mut().logical_height = height;
            shell.refresh();
        }
    });
    ui.on_drag_by({
        let shell = shell.clone();
        move |dx, dy| shell.drag_by(dx, dy)
    });
    ui.on_drag_end({
        let shell = shell.clone();
        move || shell.drag_end()
    });

    let weak_shell = Rc::downgrade(&shell);
    shell.wallpaper_watch.start(TimerMode::Repeated, Duration::from_secs(3), move || {
        if let Some(shell) = weak_shell.upgrade() {
            shell.check_wallpaper();
        }
    });

    platform::setup(&ui, {
        let shell = shell.clone();
        move |scale| {
            shell.place.borrow_mut().scale = scale;
            shell.refresh();
        }
    });

    ui.run()
}

/// Checking a parent also checks (or unchecks) its sub-items.
fn toggle(model: &VecModel<TodoItem>, idx: usize) {
    let Some(mut it) = model.row_data(idx) else { return };
    it.done = !it.done;
    let done = it.done;
    let is_parent = !it.sub;
    model.set_row_data(idx, it);

    if is_parent {
        let mut i = idx + 1;
        while let Some(mut child) = model.row_data(i) {
            if !child.sub {
                break;
            }
            child.done = done;
            model.set_row_data(i, child);
            i += 1;
        }
    }
}
