#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod glass;
mod platform;
mod shell;
mod store;
mod tray;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, SystemTime};

use chrono::{Datelike, NaiveDate};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};

use store::{Entry, Lists, Range};

slint::include_modules!();

const WEEKDAYS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
/// Row geometry in ui/app.slint, used to work out where a dragged item lands.
const HEADER_HEIGHT: f32 = 32.0;
const ROW_HEIGHT: f32 = 34.0;
const UNDO_LIMIT: usize = 20;
const HOTKEY_NAMES: [&str; 4] = ["Win+Alt+T", "Ctrl+Alt+T", "Ctrl+Shift+Space", "关闭"];
const DEFAULT_CLARITY: f32 = 15.0;

fn hotkey(index: usize) -> Option<HotKey> {
    match index {
        0 => Some(HotKey::new(Some(Modifiers::META | Modifiers::ALT), Code::KeyT)),
        1 => Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyT)),
        2 => Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space)),
        _ => None,
    }
}

// ---------- settings ----------

struct Settings {
    data_dir: Option<PathBuf>,
    /// 0 frosted … 100 clear
    clarity: f32,
    hotkey: usize,
}

impl Settings {
    fn file() -> Option<PathBuf> {
        platform::config_dir().map(|d| d.join("settings.txt"))
    }

    fn load() -> Settings {
        let mut s = Settings { data_dir: None, clarity: DEFAULT_CLARITY, hotkey: 0 };
        let text = Self::file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "data_dir" if !value.is_empty() => s.data_dir = Some(PathBuf::from(value)),
                "clarity" => s.clarity = value.parse().unwrap_or(DEFAULT_CLARITY),
                "hotkey" => s.hotkey = value.parse().unwrap_or(0).min(HOTKEY_NAMES.len() - 1),
                _ => {}
            }
        }
        s
    }

    fn save(&self) {
        let Some(file) = Self::file() else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = format!(
            "data_dir={}\nclarity={}\nhotkey={}\n",
            self.data_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            self.clarity.round(),
            self.hotkey
        );
        let _ = std::fs::write(file, text);
    }

    fn data_dir(&self) -> PathBuf {
        self.data_dir
            .clone()
            .or_else(platform::config_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

// ---------- controller ----------

struct Todo {
    ui: slint::Weak<App>,
    shell: Rc<shell::Shell>,
    settings: RefCell<Settings>,
    lists: RefCell<Lists>,
    undo: RefCell<Vec<Lists>>,
    models: [Rc<VecModel<TodoItem>>; 3],
    day: Cell<NaiveDate>,
    save_timer: Timer,
    toast_timer: Timer,
    tick_timer: Timer,
    ticks: Cell<u32>,
    /// modification times of the list files right after we wrote them
    written: RefCell<[Option<SystemTime>; 3]>,
    history_cache: RefCell<Option<(Option<SystemTime>, Rc<Vec<store::HistoryEntry>>)>>,
    hotkeys: Option<GlobalHotKeyManager>,
    active_hotkey: RefCell<Option<HotKey>>,
    tray: Option<tray::Tray>,
    instance: platform::Instance,
    raised: Cell<bool>,
    visible: Cell<bool>,
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// An item plus the sub-items that follow it (a sub-item on its own is a block of one).
fn block_len(list: &[Entry], idx: usize) -> usize {
    if list[idx].sub {
        return 1;
    }
    1 + list[idx + 1..].iter().take_while(|e| e.sub).count()
}

fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    let weekday = WEEKDAYS[day.weekday().num_days_from_monday() as usize];
    if day.year() == today.year() {
        format!("{}月{}日 {}", day.month(), day.day(), weekday)
    } else {
        format!("{}年{}月{}日 {}", day.year(), day.month(), day.day(), weekday)
    }
}

impl Todo {
    fn data_dir(&self) -> PathBuf {
        self.settings.borrow().data_dir()
    }

    fn sync(&self) {
        let lists = self.lists.borrow();
        for (cat, model) in self.models.iter().enumerate() {
            model.set_vec(
                lists[cat]
                    .iter()
                    .map(|e| TodoItem { text: e.text.as_str().into(), done: e.done, sub: e.sub })
                    .collect::<Vec<_>>(),
            );
        }
    }

    /// Every user change goes through here: remembered for undo, shown, and saved shortly after.
    fn mutate(self: &Rc<Self>, change: impl FnOnce(&mut Lists)) {
        {
            let mut undo = self.undo.borrow_mut();
            undo.push(self.lists.borrow().clone());
            if undo.len() > UNDO_LIMIT {
                undo.remove(0);
            }
        }
        {
            let mut lists = self.lists.borrow_mut();
            change(&mut lists);
            for list in lists.iter_mut() {
                store::normalize(list);
            }
        }
        self.sync();
        self.schedule_save();
    }

    fn schedule_save(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        self.save_timer.start(TimerMode::SingleShot, Duration::from_millis(300), move || {
            if let Some(me) = me.upgrade() {
                me.save_now();
            }
        });
    }

    fn save_now(&self) {
        self.save_timer.stop();
        let dir = self.data_dir();
        if store::save(&dir, &self.lists.borrow()).is_err() {
            self.toast("保存失败，请检查数据目录", false);
            return;
        }
        let paths = store::list_paths(&dir);
        *self.written.borrow_mut() = [mtime(&paths[0]), mtime(&paths[1]), mtime(&paths[2])];
    }

    /// Picks up edits made to the Markdown files outside the app.
    fn reload_if_changed(&self) {
        if self.save_timer.running() {
            return;
        }
        let dir = self.data_dir();
        let paths = store::list_paths(&dir);
        let now = [mtime(&paths[0]), mtime(&paths[1]), mtime(&paths[2])];
        if now != *self.written.borrow() {
            *self.lists.borrow_mut() = store::load(&dir);
            *self.written.borrow_mut() = now;
            self.sync();
        }
    }

    /// Moves items finished before today into the history.
    fn roll_over(&self) {
        let today = store::today();
        let moved = store::take_finished(&mut self.lists.borrow_mut(), today);
        if moved.is_empty() {
            return;
        }
        let dir = self.data_dir();
        let _ = store::append_history(&dir, &moved);
        self.undo.borrow_mut().clear();
        self.sync();
        self.save_now();
    }

    fn update_date(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let today = store::today();
        self.day.set(today);
        ui.set_date_text(format!("{}月{}日", today.month(), today.day()).into());
        ui.set_weekday_text(WEEKDAYS[today.weekday().num_days_from_monday() as usize].into());
    }

    fn toast(&self, text: &str, undo: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_toast_text(text.into());
        ui.set_toast_undo(undo);
        let weak = self.ui.clone();
        self.toast_timer.start(TimerMode::SingleShot, Duration::from_secs(4), move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_toast_text("".into());
            }
        });
    }

    fn undo(self: &Rc<Self>) {
        let Some(previous) = self.undo.borrow_mut().pop() else {
            self.toast("没有可以撤销的操作", false);
            return;
        };
        *self.lists.borrow_mut() = previous;
        self.sync();
        self.schedule_save();
        self.toast("已撤销", false);
    }

    // ----- list actions -----

    fn toggle(self: &Rc<Self>, cat: usize, idx: usize) {
        self.mutate(|lists| {
            let list = &mut lists[cat];
            if idx >= list.len() {
                return;
            }
            let done = !list[idx].done;
            let len = block_len(list, idx);
            for e in &mut list[idx..idx + len] {
                e.done = done;
                e.done_at = if done { Some(store::now()) } else { None };
            }
        });
    }

    fn add(self: &Rc<Self>, cat: usize, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let entry = Entry::new(text);
        self.mutate(|lists| lists[cat].push(entry));
    }

    fn remove(self: &Rc<Self>, cat: usize, idx: usize) {
        let Some(name) = self.lists.borrow()[cat].get(idx).map(|e| e.text.clone()) else { return };
        self.mutate(|lists| {
            let len = block_len(&lists[cat], idx);
            lists[cat].drain(idx..idx + len);
        });
        self.toast(&format!("已删除「{name}」"), true);
    }

    fn rename(self: &Rc<Self>, cat: usize, idx: usize, text: &str) {
        let text = text.trim().to_string();
        let current = self.lists.borrow()[cat].get(idx).map(|e| e.text.clone());
        match current {
            None => {}
            Some(_) if text.is_empty() => self.remove(cat, idx),
            Some(old) if old == text => {}
            Some(_) => self.mutate(|lists| lists[cat][idx].text = text),
        }
    }

    fn indent(self: &Rc<Self>, cat: usize, idx: usize) {
        self.mutate(|lists| {
            let list = &mut lists[cat];
            if idx < list.len() && idx > 0 {
                list[idx].sub = !list[idx].sub;
            } else if idx == 0 && !list.is_empty() {
                list[0].sub = false;
            }
        });
    }

    fn move_to(self: &Rc<Self>, cat: usize, idx: usize, to: usize) {
        if cat == to {
            return;
        }
        self.mutate(|lists| {
            if idx >= lists[cat].len() {
                return;
            }
            let len = block_len(&lists[cat], idx);
            let mut block: Vec<Entry> = lists[cat].drain(idx..idx + len).collect();
            block[0].sub = false;
            lists[to].extend(block);
        });
    }

    /// Where an item dragged to `y` (list content coordinates) would land,
    /// and the y of the line that shows it.
    fn drop_target(&self, y: f32) -> (usize, usize, f32) {
        let lists = self.lists.borrow();
        let mut top = 0.0;
        for (cat, list) in lists.iter().enumerate() {
            let rows_top = top + HEADER_HEIGHT;
            let end = rows_top + list.len() as f32 * ROW_HEIGHT;
            if y < end || cat == 2 {
                let slot = ((y - rows_top) / ROW_HEIGHT).round().clamp(0.0, list.len() as f32) as usize;
                return (cat, slot, rows_top + slot as f32 * ROW_HEIGHT);
            }
            top = end;
        }
        unreachable!()
    }

    fn reorder_move(&self, y: f32) {
        let (_, _, line) = self.drop_target(y);
        if let Some(ui) = self.ui.upgrade() {
            ui.set_drop_y(line);
        }
    }

    fn reorder_end(self: &Rc<Self>, cat: usize, idx: usize, y: f32) {
        if let Some(ui) = self.ui.upgrade() {
            ui.set_drop_y(-1.0);
        }
        let (to, slot, _) = self.drop_target(y);
        {
            let lists = self.lists.borrow();
            if idx >= lists[cat].len() {
                return;
            }
            let len = block_len(&lists[cat], idx);
            if to == cat && slot >= idx && slot <= idx + len {
                return; // dropped onto itself
            }
        }
        self.mutate(|lists| {
            let len = block_len(&lists[cat], idx);
            let mut block: Vec<Entry> = lists[cat].drain(idx..idx + len).collect();
            let mut slot = slot;
            if to == cat && slot > idx {
                slot -= len;
            }
            if slot == 0 {
                block[0].sub = false;
            }
            let slot = slot.min(lists[to].len());
            lists[to].splice(slot..slot, block);
        });
    }

    // ----- history -----

    fn history(&self) -> Rc<Vec<store::HistoryEntry>> {
        let dir = self.data_dir();
        let stamp = mtime(&store::history_path(&dir));
        if let Some((cached_stamp, entries)) = self.history_cache.borrow().as_ref() {
            if *cached_stamp == stamp {
                return entries.clone();
            }
        }
        let entries = Rc::new(store::load_history(&dir));
        *self.history_cache.borrow_mut() = Some((stamp, entries.clone()));
        entries
    }

    fn search_history(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let range = match ui.get_history_range() {
            0 => Range::All,
            1 => Range::Today,
            2 => Range::Days(7),
            3 => Range::Days(30),
            4 => Range::ThisMonth,
            _ => Range::Between(
                store::parse_day(&ui.get_history_from()),
                store::parse_day(&ui.get_history_to()),
            ),
        };
        let history = self.history();
        let results = store::search(&history, &ui.get_history_query(), &range);
        let today = store::today();
        let mut rows = Vec::with_capacity(results.len() + 16);
        let mut last_day = None;
        for (entry, span) in &results {
            let day = entry.done_at.date();
            if last_day != Some(day) {
                last_day = Some(day);
                rows.push(HistoryRow {
                    heading: true,
                    before: day_label(day, today).into(),
                    hit: "".into(),
                    after: "".into(),
                    category: 0,
                    time: "".into(),
                    sub: false,
                });
            }
            let chars: Vec<char> = entry.text.chars().collect();
            let (before, hit, after) = match span {
                Some((a, b)) => (
                    chars[..*a].iter().collect::<String>(),
                    chars[*a..*b].iter().collect::<String>(),
                    chars[*b..].iter().collect::<String>(),
                ),
                None => (String::new(), String::new(), entry.text.clone()),
            };
            rows.push(HistoryRow {
                heading: false,
                before: before.into(),
                hit: hit.into(),
                after: after.into(),
                category: entry.category as i32,
                time: entry.done_at.format("%H:%M").to_string().into(),
                sub: entry.sub,
            });
        }
        ui.set_history_count(results.len() as i32);
        ui.set_history_rows(ModelRc::new(VecModel::from(rows)));
    }

    // ----- settings -----

    fn set_clarity(&self, value: f32) {
        let value = value.clamp(0.0, 100.0);
        self.settings.borrow_mut().clarity = value;
        self.settings.borrow().save();
        if let Some(ui) = self.ui.upgrade() {
            ui.set_clarity(value);
        }
        self.shell.set_clarity(value / 100.0);
    }

    fn apply_hotkey(&self, index: usize) -> bool {
        let Some(manager) = &self.hotkeys else { return false };
        if let Some(old) = self.active_hotkey.borrow_mut().take() {
            let _ = manager.unregister(old);
        }
        match hotkey(index) {
            Some(key) => {
                if manager.register(key.clone()).is_ok() {
                    *self.active_hotkey.borrow_mut() = Some(key);
                    true
                } else {
                    false
                }
            }
            None => true,
        }
    }

    fn cycle_hotkey(&self) {
        let next = (self.settings.borrow().hotkey + 1) % HOTKEY_NAMES.len();
        self.settings.borrow_mut().hotkey = next;
        self.settings.borrow().save();
        if !self.apply_hotkey(next) {
            self.toast(&format!("{} 已被其它程序占用", HOTKEY_NAMES[next]), false);
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.set_hotkey_text(HOTKEY_NAMES[next].into());
        }
    }

    fn change_data_dir(&self) {
        let Some(dir) = rfd::FileDialog::new().set_title("选择数据目录").pick_folder() else { return };
        if dir == self.data_dir() {
            return;
        }
        let old = self.data_dir();
        if store::save(&dir, &self.lists.borrow()).is_err() {
            self.toast("这个文件夹无法写入", false);
            return;
        }
        let old_history = store::history_path(&old);
        let new_history = store::history_path(&dir);
        if old_history.is_file() && !new_history.exists() {
            let _ = std::fs::copy(&old_history, &new_history);
        }
        self.settings.borrow_mut().data_dir = Some(dir.clone());
        self.settings.borrow().save();
        *self.history_cache.borrow_mut() = None;
        self.save_now();
        if let Some(ui) = self.ui.upgrade() {
            ui.set_data_dir(dir.display().to_string().into());
        }
        self.toast("数据目录已更改", false);
    }

    // ----- window -----

    fn raise(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !self.visible.get() {
            let _ = ui.show();
            self.visible.set(true);
        }
        platform::raise(&ui);
        ui.invoke_focus_input();
        self.raised.set(true);
    }

    fn lower(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        platform::lower(&ui);
        self.raised.set(false);
    }

    fn toggle_visible(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.visible.get() {
            let _ = ui.hide();
            self.visible.set(false);
            self.raised.set(false);
        } else {
            self.raise();
        }
    }

    fn quit(&self) {
        self.save_now();
        let _ = slint::quit_event_loop();
    }

    /// Runs five times a second: tray, hotkey, second launches, focus; and every 3 s
    /// external edits and the date.
    fn tick(&self) {
        if let Some(tray) = &self.tray {
            for action in tray.poll() {
                match action {
                    tray::TrayAction::Toggle => self.toggle_visible(),
                    tray::TrayAction::Settings => {
                        self.raise();
                        if let Some(ui) = self.ui.upgrade() {
                            ui.set_page(1);
                        }
                    }
                    tray::TrayAction::Quit => self.quit(),
                }
            }
        }
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            let ours = self.active_hotkey.borrow().as_ref().is_some_and(|k| k.id() == event.id);
            if ours && event.state == HotKeyState::Pressed {
                if self.raised.get() {
                    self.lower();
                } else {
                    self.raise();
                }
            }
        }
        if self.instance.take_show_request() {
            self.raise();
        }
        if self.raised.get() {
            if let Some(ui) = self.ui.upgrade() {
                if !platform::is_foreground(&ui) {
                    self.lower();
                }
            }
        }

        let n = self.ticks.get().wrapping_add(1);
        self.ticks.set(n);
        if n % 15 == 0 {
            self.reload_if_changed();
            if store::today() != self.day.get() {
                self.update_date();
                self.roll_over();
            }
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // a second launch just brings the running copy forward
    let Some(instance) = platform::single_instance() else { return Ok(()) };

    let ui = App::new()?;
    let settings = Settings::load();
    let data_dir = settings.data_dir();

    let shell = shell::Shell::new(&ui, settings.clarity / 100.0);
    let models: [Rc<VecModel<TodoItem>>; 3] = Default::default();
    ui.set_urgent(ModelRc::from(models[0].clone()));
    ui.set_todo(ModelRc::from(models[1].clone()));
    ui.set_longterm(ModelRc::from(models[2].clone()));
    ui.set_clarity(settings.clarity);
    ui.set_hotkey_text(HOTKEY_NAMES[settings.hotkey].into());
    ui.set_data_dir(data_dir.display().to_string().into());
    ui.set_autostart(platform::autostart_enabled());

    let hotkey_index = settings.hotkey;
    let todo = Rc::new(Todo {
        ui: ui.as_weak(),
        shell: shell.clone(),
        settings: RefCell::new(settings),
        lists: RefCell::new(store::load(&data_dir)),
        undo: RefCell::new(Vec::new()),
        models,
        day: Cell::new(store::today()),
        save_timer: Timer::default(),
        toast_timer: Timer::default(),
        tick_timer: Timer::default(),
        ticks: Cell::new(0),
        written: RefCell::new([None; 3]),
        history_cache: RefCell::new(None),
        hotkeys: GlobalHotKeyManager::new().ok(),
        active_hotkey: RefCell::new(None),
        tray: tray::Tray::new(),
        instance,
        raised: Cell::new(false),
        visible: Cell::new(true),
    });
    {
        let dir = todo.data_dir();
        let paths = store::list_paths(&dir);
        *todo.written.borrow_mut() = [mtime(&paths[0]), mtime(&paths[1]), mtime(&paths[2])];
    }
    todo.update_date();
    todo.roll_over();
    todo.sync();
    if !todo.apply_hotkey(hotkey_index) {
        todo.toast(&format!("{} 已被其它程序占用", HOTKEY_NAMES[hotkey_index]), false);
    }

    // ----- list -----
    let t = todo.clone();
    ui.on_toggle(move |c, i| t.toggle(c as usize, i as usize));
    let t = todo.clone();
    ui.on_add(move |c, text| t.add(c as usize, &text));
    let t = todo.clone();
    ui.on_remove(move |c, i| t.remove(c as usize, i as usize));
    let t = todo.clone();
    ui.on_rename(move |c, i, text| t.rename(c as usize, i as usize, &text));
    let t = todo.clone();
    ui.on_indent(move |c, i| t.indent(c as usize, i as usize));
    let t = todo.clone();
    ui.on_move_to(move |c, i, to| t.move_to(c as usize, i as usize, to as usize));
    let t = todo.clone();
    ui.on_undo(move || t.undo());
    let t = todo.clone();
    ui.on_reorder_move(move |_, _, y| t.reorder_move(y));
    let t = todo.clone();
    ui.on_reorder_end(move |c, i, y| t.reorder_end(c as usize, i as usize, y));
    let t = todo.clone();
    ui.on_lower(move || t.lower());

    // ----- settings and history -----
    let t = todo.clone();
    ui.on_set_autostart(move |on| {
        if let Some(ui) = t.ui.upgrade() {
            ui.set_autostart(platform::set_autostart(on));
        }
    });
    let t = todo.clone();
    ui.on_set_clarity(move |v| t.set_clarity(v));
    let t = todo.clone();
    ui.on_cycle_hotkey(move || t.cycle_hotkey());
    let t = todo.clone();
    ui.on_change_data_dir(move || t.change_data_dir());
    let t = todo.clone();
    ui.on_open_data_dir(move || {
        let dir = t.data_dir();
        let _ = std::fs::create_dir_all(&dir);
        platform::open_folder(&dir);
    });
    let t = todo.clone();
    ui.on_quit(move || t.quit());
    let t = todo.clone();
    ui.on_search_history(move || t.search_history());

    // ----- window -----
    let s = shell.clone();
    ui.on_drag_start(move || s.begin_move());
    let s = shell.clone();
    ui.on_drag_by(move |dx, dy| s.drag_by(dx, dy));
    let s = shell.clone();
    ui.on_resize_by(move |edges, dx, dy| s.resize_by(edges, dx, dy));
    let s = shell.clone();
    ui.on_drag_end(move || s.drag_end());

    let weak: Weak<Todo> = Rc::downgrade(&todo);
    todo.tick_timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        if let Some(todo) = weak.upgrade() {
            todo.tick();
        }
    });

    let s = shell.clone();
    platform::setup(&ui, move |scale| s.set_scale(scale));

    ui.show()?;
    slint::run_event_loop_until_quit()?;
    todo.save_now();
    Ok(())
}
