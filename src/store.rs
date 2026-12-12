//! Todo data as plain Markdown task lists.
//!
//! One file per category (urgent.md, todo.md, longterm.md) plus history.md, which only
//! grows. Creation and completion times hide in an HTML comment so the files still read
//! as normal Markdown and can be edited by hand:
//!
//! ```markdown
//! - [ ] 写周报 <!-- c:2026-12-12T10:00 -->
//!   - [x] 收集数据 <!-- c:2026-12-12T10:01 d:2026-12-12T11:20 -->
//! ```

use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime};

pub const CATEGORIES: [&str; 3] = ["紧急", "待办", "长期"];
const FILES: [&str; 3] = ["urgent.md", "todo.md", "longterm.md"];
const HISTORY_FILE: &str = "history.md";
const TIME_FORMAT: &str = "%Y-%m-%dT%H:%M";

#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    pub text: String,
    pub done: bool,
    pub sub: bool,
    pub created: NaiveDateTime,
    pub done_at: Option<NaiveDateTime>,
}

impl Entry {
    pub fn new(text: &str) -> Entry {
        Entry { text: text.to_string(), done: false, sub: false, created: now(), done_at: None }
    }
}

pub type Lists = [Vec<Entry>; 3];

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub text: String,
    pub category: usize,
    pub sub: bool,
    pub done_at: NaiveDateTime,
}

pub fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

// ---------- parsing ----------

struct Line {
    sub: bool,
    done: bool,
    text: String,
    created: Option<NaiveDateTime>,
    done_at: Option<NaiveDateTime>,
}

fn parse_line(line: &str) -> Option<Line> {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    let sub = indent.contains('\t') || indent.chars().count() >= 2;
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;

    let (done, rest) = if let Some(r) = rest.strip_prefix("[ ]") {
        (false, r)
    } else if let Some(r) = rest.strip_prefix("[x]").or_else(|| rest.strip_prefix("[X]")) {
        (true, r)
    } else {
        (false, rest)
    };

    let (mut text, comment) = match rest.find("<!--") {
        Some(start) => {
            let after = &rest[start + 4..];
            let end = after.find("-->").unwrap_or(after.len());
            let tail = after.get(end + 3..).unwrap_or("");
            (format!("{}{}", &rest[..start], tail), after[..end].to_string())
        }
        None => (rest.to_string(), String::new()),
    };
    text = text.trim().to_string();
    if text.is_empty() {
        return None;
    }

    let mut created = None;
    let mut done_at = None;
    for token in comment.split_whitespace() {
        if let Some(v) = token.strip_prefix("c:") {
            created = NaiveDateTime::parse_from_str(v, TIME_FORMAT).ok();
        } else if let Some(v) = token.strip_prefix("d:") {
            done_at = NaiveDateTime::parse_from_str(v, TIME_FORMAT).ok();
        }
    }
    Some(Line { sub, done, text, created, done_at })
}

fn meta(created: Option<NaiveDateTime>, done_at: Option<NaiveDateTime>) -> String {
    let mut parts = Vec::new();
    if let Some(c) = created {
        parts.push(format!("c:{}", c.format(TIME_FORMAT)));
    }
    if let Some(d) = done_at {
        parts.push(format!("d:{}", d.format(TIME_FORMAT)));
    }
    if parts.is_empty() { String::new() } else { format!(" <!-- {} -->", parts.join(" ")) }
}

fn to_markdown(list: &[Entry]) -> String {
    let mut out = String::new();
    for e in list {
        out.push_str(&format!(
            "{}- [{}] {}{}\n",
            if e.sub { "  " } else { "" },
            if e.done { 'x' } else { ' ' },
            e.text.replace('\n', " "),
            meta(Some(e.created), e.done_at)
        ));
    }
    out
}

/// A list can't start with a sub-item: it would have no parent.
pub fn normalize(list: &mut [Entry]) {
    if let Some(first) = list.first_mut() {
        first.sub = false;
    }
}

// ---------- files ----------

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

pub fn list_paths(dir: &Path) -> [PathBuf; 3] {
    [dir.join(FILES[0]), dir.join(FILES[1]), dir.join(FILES[2])]
}

pub fn history_path(dir: &Path) -> PathBuf {
    dir.join(HISTORY_FILE)
}

pub fn load(dir: &Path) -> Lists {
    let paths = list_paths(dir);
    let mut lists: Lists = Default::default();
    for (cat, path) in paths.iter().enumerate() {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        for line in text.lines() {
            if let Some(l) = parse_line(line) {
                lists[cat].push(Entry {
                    text: l.text,
                    done: l.done,
                    sub: l.sub,
                    created: l.created.unwrap_or_else(now),
                    done_at: if l.done { Some(l.done_at.unwrap_or_else(now)) } else { None },
                });
            }
        }
        normalize(&mut lists[cat]);
    }
    lists
}

pub fn save(dir: &Path, lists: &Lists) -> std::io::Result<()> {
    for (cat, path) in list_paths(dir).iter().enumerate() {
        write_atomic(path, &to_markdown(&lists[cat]))?;
    }
    Ok(())
}

/// Moves finished items whose completion day is before `today` out of the lists.
/// A finished parent takes its sub-items with it; a finished sub-item waits for its parent.
pub fn take_finished(lists: &mut Lists, today: NaiveDate) -> Vec<(usize, Entry)> {
    let mut moved = Vec::new();
    for (cat, list) in lists.iter_mut().enumerate() {
        let mut keep = Vec::with_capacity(list.len());
        let mut taking = false;
        for e in list.drain(..) {
            if !e.sub {
                taking = e.done && e.done_at.map(|d| d.date() < today).unwrap_or(true);
            }
            if taking {
                moved.push((cat, e));
            } else {
                keep.push(e);
            }
        }
        normalize(&mut keep);
        *list = keep;
    }
    moved
}

/// Appends finished items to history.md, grouped under `## YYYY-MM-DD` headings.
pub fn append_history(dir: &Path, items: &[(usize, Entry)]) -> std::io::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let path = history_path(dir);
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut last_heading = text.lines().rev().find_map(|l| l.strip_prefix("## ").map(|d| d.trim().to_string()));

    let mut sorted: Vec<&(usize, Entry)> = items.iter().collect();
    sorted.sort_by_key(|(_, e)| e.done_at.unwrap_or(e.created).date());
    for (cat, e) in sorted {
        let day = e.done_at.unwrap_or(e.created).date().format("%Y-%m-%d").to_string();
        if last_heading.as_deref() != Some(day.as_str()) {
            if !text.is_empty() && !text.ends_with("\n\n") {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push('\n');
            }
            text.push_str(&format!("## {day}\n"));
            last_heading = Some(day);
        }
        text.push_str(&format!(
            "{}- [x] {} #{}{}\n",
            if e.sub { "  " } else { "" },
            e.text,
            CATEGORIES[*cat],
            meta(Some(e.created), e.done_at.or(Some(e.created)))
        ));
    }
    write_atomic(&path, &text)
}

pub fn load_history(dir: &Path) -> Vec<HistoryEntry> {
    let Ok(text) = std::fs::read_to_string(history_path(dir)) else { return Vec::new() };
    let mut out = Vec::new();
    let mut heading_day: Option<NaiveDate> = None;
    for line in text.lines() {
        if let Some(d) = line.strip_prefix("## ") {
            heading_day = NaiveDate::parse_from_str(d.trim(), "%Y-%m-%d").ok();
            continue;
        }
        let Some(l) = parse_line(line) else { continue };
        let mut text = l.text;
        let mut category = 1;
        for (i, name) in CATEGORIES.iter().enumerate() {
            if let Some(stripped) = text.strip_suffix(&format!("#{name}")) {
                text = stripped.trim_end().to_string();
                category = i;
                break;
            }
        }
        let done_at = l
            .done_at
            .or_else(|| heading_day.and_then(|d| d.and_hms_opt(0, 0, 0)))
            .or(l.created);
        if let Some(done_at) = done_at {
            out.push(HistoryEntry { text, category, sub: l.sub, done_at });
        }
    }
    out
}

// ---------- history search ----------

pub enum Range {
    All,
    Today,
    Days(i64),
    ThisMonth,
    Between(Option<NaiveDate>, Option<NaiveDate>),
}

impl Range {
    fn contains(&self, day: NaiveDate, today: NaiveDate) -> bool {
        match self {
            Range::All => true,
            Range::Today => day == today,
            Range::Days(n) => day > today - chrono::Duration::days(*n) && day <= today,
            Range::ThisMonth => day.year() == today.year() && day.month() == today.month(),
            Range::Between(from, to) => from.map_or(true, |f| day >= f) && to.map_or(true, |t| day <= t),
        }
    }
}

/// Lenient date input: 2026-12-01, 2026/12/1, 2026.12.1 or 20261201.
pub fn parse_day(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let normalized: String = s.chars().map(|c| if c == '/' || c == '.' { '-' } else { c }).collect();
    NaiveDate::parse_from_str(&normalized, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(&normalized, "%Y%m%d"))
        .ok()
}

/// Matching entries, newest first, with the (char) span of the first match for highlighting.
pub fn search(history: &[HistoryEntry], query: &str, range: &Range) -> Vec<(HistoryEntry, Option<(usize, usize)>)> {
    let today = today();
    let needle: Vec<char> = query.trim().chars().flat_map(|c| c.to_lowercase()).collect();
    let mut out: Vec<(HistoryEntry, Option<(usize, usize)>)> = history
        .iter()
        .filter(|e| range.contains(e.done_at.date(), today))
        .filter_map(|e| {
            if needle.is_empty() {
                return Some((e.clone(), None));
            }
            let hay: Vec<char> = e.text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
            (0..hay.len().saturating_sub(needle.len() - 1).max(0))
                .find(|&i| hay.len() >= i + needle.len() && hay[i..i + needle.len()] == needle[..])
                .map(|i| (e.clone(), Some((i, i + needle.len()))))
        })
        .collect();
    out.sort_by(|a, b| b.0.done_at.cmp(&a.0.done_at));
    out.truncate(500);
    out
}
