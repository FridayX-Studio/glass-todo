#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod platform;

use std::rc::Rc;

use chrono::{Datelike, Local};
use slint::{Model, ModelRc, VecModel};

slint::include_modules!();

const WEEKDAYS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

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
    ui.on_resized({
        let weak = ui.as_weak();
        move |height| {
            if let Some(ui) = weak.upgrade() {
                platform::place(&ui, height);
            }
        }
    });

    platform::setup(&ui);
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
