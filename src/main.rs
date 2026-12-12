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

/// Default logical window size, and the smallest it can be resized to.
const DEFAULT_SIZE: (f32, f32) = (320.0, 440.0);
const MIN_SIZE: (f32, f32) = (240.0, 180.0);
/// Logical gap kept between a snapped window and the screen edge / taskbar.
const MARGIN: f32 = 12.0;
/// Logical distance from an edge within which a released window snaps to it.
const SNAP: f32 = 48.0;

/// Where the window is. The bottom edge is the anchor, so a taller window grows upwards.
/// x and bottom are physical pixels; width and height are logical.
struct Placement {
    x: i32,
    bottom: i32,
    width: f32,
    height: f32,
    scale: f32,
}

impl Placement {
    fn physical_size(&self) -> (i32, i32) {
        ((self.width * self.scale).round().max(1.0) as i32, (self.height * self.scale).round().max(1.0) as i32)
    }

    /// Keeps the window inside the work area.
    fn clamp(&mut self) {
        let wa = platform::work_area();
        let max_w = (wa.right - wa.left) as f32 / self.scale;
        let max_h = (wa.bottom - wa.top) as f32 / self.scale;
        self.width = self.width.clamp(MIN_SIZE.0.min(max_w), max_w);
        self.height = self.height.clamp(MIN_SIZE.1.min(max_h), max_h);
        let (w, h) = self.physical_size();
        self.x = self.x.clamp(wa.left, (wa.right - w).max(wa.left));
        self.bottom = self.bottom.clamp((wa.top + h).min(wa.bottom), wa.bottom);
    }
}

/// Owns the window position and size and the glass backdrop, and keeps them in sync.
struct Shell {
    ui: slint::Weak<App>,
    place: RefCell<Placement>,
    backdrop: RefCell<glass::Backdrop>,
    /// Capturing the desktop layer works; otherwise we fall back to the wallpaper file.
    desktop_capture: Cell<bool>,
    /// Being dragged, resized or gliding into place.
    moving: Cell<bool>,
    wallpaper_sig: RefCell<String>,
    snap_anim: Timer,
    watch: Timer,
}

impl Shell {
    /// Applies size and position to the window and redraws the glass for its spot.
    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut p = self.place.borrow_mut();
        p.clamp();
        let (w, h) = p.physical_size();
        let y = p.bottom - h;
        ui.set_win_width(p.width);
        ui.set_win_height(p.height);
        ui.window().set_position(PhysicalPosition::new(p.x, y));
        let (pixels, dark) = self.backdrop.borrow().render(p.x, y, w as u32, h as u32, p.scale);
        ui.set_glass(Image::from_rgb8(pixels));
        ui.global::<Style>().set_dark(dark);
    }

    /// Re-captures the desktop around the window. Returns true if what is behind changed.
    fn capture_fine(&self) -> bool {
        if !self.desktop_capture.get() {
            return false;
        }
        let (x, y, w, h) = {
            let p = self.place.borrow();
            let (w, h) = p.physical_size();
            let m = (glass::FINE_MARGIN * p.scale).round() as i32;
            (p.x - m, p.bottom - h - m, w + 2 * m, h + 2 * m)
        };
        match platform::capture_desktop(|cap| glass::Layer::fine(cap, x, y, w, h)) {
            Some(Some(layer)) => {
                let mut b = self.backdrop.borrow_mut();
                if b.fine.as_ref() == Some(&layer) {
                    return false;
                }
                b.fine = Some(layer);
                true
            }
            Some(None) => false,
            None => {
                // Windows would not render the desktop: use the wallpaper file from now on.
                self.desktop_capture.set(false);
                let (sw, sh) = platform::screen_size();
                *self.backdrop.borrow_mut() = glass::Backdrop::from_wallpaper(&platform::wallpaper(), sw, sh);
                true
            }
        }
    }

    /// Start of a drag or resize: keep a low-resolution copy of the whole desktop meanwhile.
    fn begin_move(&self) {
        self.snap_anim.stop();
        if self.moving.replace(true) || !self.desktop_capture.get() {
            return;
        }
        if let Some(coarse) = platform::capture_desktop(|cap| glass::Layer::coarse(cap)) {
            self.backdrop.borrow_mut().coarse = Some(coarse);
        }
    }

    /// The window has settled: capture its new surroundings sharply and free the big copy.
    fn settle(&self) {
        self.moving.set(false);
        if self.desktop_capture.get() {
            self.capture_fine();
            self.backdrop.borrow_mut().coarse = None;
        }
        self.refresh();
    }

    fn drag_by(&self, dx: f32, dy: f32) {
        {
            let mut p = self.place.borrow_mut();
            p.x += (dx * p.scale).round() as i32;
            p.bottom += (dy * p.scale).round() as i32;
        }
        self.refresh();
    }

    /// `edges`: 1 left, 2 top, 4 right, 8 bottom. The opposite edges stay put.
    fn resize_by(&self, edges: i32, dx: f32, dy: f32) {
        {
            let mut p = self.place.borrow_mut();
            if edges & 1 != 0 {
                let width = (p.width - dx).max(MIN_SIZE.0);
                p.x += ((p.width - width) * p.scale).round() as i32;
                p.width = width;
            }
            if edges & 4 != 0 {
                p.width = (p.width + dx).max(MIN_SIZE.0);
            }
            if edges & 2 != 0 {
                p.height = (p.height - dy).max(MIN_SIZE.1);
            }
            if edges & 8 != 0 {
                let height = (p.height + dy).max(MIN_SIZE.1);
                p.bottom += ((height - p.height) * p.scale).round() as i32;
                p.height = height;
            }
        }
        self.refresh();
    }

    /// On release: glide to the right / bottom edge if close to it, then remember the spot.
    fn drag_end(self: &Rc<Self>) {
        let (from, to, size) = {
            let mut p = self.place.borrow_mut();
            p.clamp();
            let (w, _) = p.physical_size();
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
            ((p.x, p.bottom), to, (p.width, p.height))
        };
        save_layout(to, size);
        if from == to {
            self.settle();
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
                me.settle();
            }
        });
    }

    /// Every few seconds: pick up new icons, files or a new wallpaper behind the window.
    fn check_background(&self) {
        if self.moving.get() {
            return;
        }
        if self.desktop_capture.get() {
            if self.capture_fine() {
                self.refresh();
            }
            return;
        }
        let sig = platform::wallpaper_signature();
        if *self.wallpaper_sig.borrow() == sig {
            return;
        }
        *self.wallpaper_sig.borrow_mut() = sig;
        let (sw, sh) = platform::screen_size();
        *self.backdrop.borrow_mut() = glass::Backdrop::from_wallpaper(&platform::wallpaper(), sw, sh);
        self.refresh();
    }
}

fn layout_file() -> Option<std::path::PathBuf> {
    platform::config_dir().map(|d| d.join("window.txt"))
}

/// x bottom (physical), width height (logical)
fn load_layout() -> Option<((i32, i32), (f32, f32))> {
    let text = std::fs::read_to_string(layout_file()?).ok()?;
    let v: Vec<f32> = text.split_whitespace().filter_map(|v| v.parse().ok()).collect();
    let pos = (*v.first()? as i32, *v.get(1)? as i32);
    let size = (v.get(2).copied().unwrap_or(DEFAULT_SIZE.0), v.get(3).copied().unwrap_or(DEFAULT_SIZE.1));
    Some((pos, size))
}

fn save_layout((x, bottom): (i32, i32), (width, height): (f32, f32)) {
    if let Some(file) = layout_file() {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, format!("{x} {bottom} {} {}", width.round(), height.round()));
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
    let ((x, bottom), (width, height)) = load_layout().unwrap_or((
        (wa.right - (DEFAULT_SIZE.0 * scale).round() as i32 - margin, wa.bottom - margin),
        DEFAULT_SIZE,
    ));
    let shell = Rc::new(Shell {
        ui: ui.as_weak(),
        place: RefCell::new(Placement { x, bottom, width, height, scale }),
        backdrop: RefCell::new(glass::Backdrop { coarse: None, fine: None }),
        desktop_capture: Cell::new(true),
        moving: Cell::new(false),
        wallpaper_sig: RefCell::new(platform::wallpaper_signature()),
        snap_anim: Timer::default(),
        watch: Timer::default(),
    });
    shell.capture_fine();
    shell.refresh();

    ui.on_drag_start({
        let shell = shell.clone();
        move || shell.begin_move()
    });
    ui.on_drag_by({
        let shell = shell.clone();
        move |dx, dy| shell.drag_by(dx, dy)
    });
    ui.on_resize_by({
        let shell = shell.clone();
        move |edges, dx, dy| shell.resize_by(edges, dx, dy)
    });
    ui.on_drag_end({
        let shell = shell.clone();
        move || shell.drag_end()
    });

    let weak_shell = Rc::downgrade(&shell);
    shell.watch.start(TimerMode::Repeated, Duration::from_secs(3), move || {
        if let Some(shell) = weak_shell.upgrade() {
            shell.check_background();
        }
    });

    platform::setup(&ui, {
        let shell = shell.clone();
        move |scale| {
            shell.place.borrow_mut().scale = scale;
            shell.capture_fine();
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
