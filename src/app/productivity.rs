//! Productivity Layer cục bộ cho Dalo: Clipboard History + Smart Reminders + Global File Explorer.
//!
//! 100% lưu cục bộ trong SQLCipher (`settings` key `dalo_clipboard_v1` & `dalo_reminders_v1`)
//! và `local_files`, không phụ thuộc giao thức nhắn tin ngoài và không chặn luồng UI GPUI.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use gpui::{App, AsyncApp, Entity};
use serde::{Deserialize, Serialize};

use crate::api;
use crate::app::{spawn_bg, AppStore};
use crate::i18n::{t, Lang};
use crate::system;

pub const MAX_CLIPBOARD_ITEMS: usize = 60;
const KEY_CLIPBOARD: &str = "dalo_clipboard_v1";
const KEY_REMINDERS: &str = "dalo_reminders_v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub pinned: bool,
    pub created_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalReminder {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub thread_name: String,
    pub due_at_ms: i64,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub notified: bool,
    pub created_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorerFileItem {
    pub file_name: String,
    pub local_path: String,
    pub thread_id: String,
    pub thread_name: String,
    pub category: &'static str, // "image" | "video" | "doc" | "other"
    pub size_bytes: u64,
    pub downloaded_at: i64,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn next_id() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let base = (now_ms().max(0) as u64).wrapping_mul(1000);
    base.wrapping_add(SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 1000)
}

fn classify_file(file_name: &str, kind: &str) -> &'static str {
    let low = file_name.to_ascii_lowercase();
    let k = kind.to_ascii_lowercase();
    if k.contains("photo")
        || k.contains("img")
        || low.ends_with(".png")
        || low.ends_with(".jpg")
        || low.ends_with(".jpeg")
        || low.ends_with(".webp")
        || low.ends_with(".gif")
        || low.ends_with(".bmp")
    {
        "image"
    } else if k.contains("video")
        || low.ends_with(".mp4")
        || low.ends_with(".mov")
        || low.ends_with(".mkv")
        || low.ends_with(".webm")
        || low.ends_with(".avi")
    {
        "video"
    } else if low.ends_with(".pdf")
        || low.ends_with(".doc")
        || low.ends_with(".docx")
        || low.ends_with(".xls")
        || low.ends_with(".xlsx")
        || low.ends_with(".ppt")
        || low.ends_with(".pptx")
        || low.ends_with(".txt")
        || low.ends_with(".csv")
        || low.ends_with(".md")
    {
        "doc"
    } else {
        "other"
    }
}

pub fn fmt_bytes(b: u64) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1024 * 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else if b < 1024 * 1024 * 1024 {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", b as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn fmt_due_time(ms: i64, lang: Lang) -> String {
    if ms <= 0 {
        return String::new();
    }
    let Ok(utc) = time::OffsetDateTime::from_unix_timestamp(ms / 1000) else {
        return String::new();
    };
    let dt = time::UtcOffset::current_local_offset()
        .map(|off| utc.to_offset(off))
        .unwrap_or(utc);
    let now = now_ms();
    let prefix = if ms < now {
        t(lang, "Quá hạn · ", "Overdue · ")
    } else {
        ""
    };
    format!(
        "{prefix}{:02}:{:02} {:02}/{:02}",
        dt.hour(),
        dt.minute(),
        dt.day(),
        dt.month() as u8
    )
}

/// Tính mốc 8:00 sáng ngày mai (local time) cho nút hẹn nhanh.
pub fn tomorrow_8am_ms() -> i64 {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let next_day = now.date().next_day().unwrap_or(now.date());
    let target = next_day.midnight().assume_offset(now.offset()) + time::Duration::hours(8);
    target.unix_timestamp() * 1000
}

fn load_clipboard_sync() -> Vec<ClipboardItem> {
    api::db_get_setting(KEY_CLIPBOARD)
        .and_then(|s| serde_json::from_str::<Vec<ClipboardItem>>(&s).ok())
        .unwrap_or_default()
}

fn save_clipboard_bg(items: Vec<ClipboardItem>) {
    spawn_bg(async move {
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(raw) = serde_json::to_string(&items) {
                api::db_set_setting(KEY_CLIPBOARD, &raw);
            }
        })
        .await;
    });
}

fn load_reminders_sync() -> Vec<LocalReminder> {
    api::db_get_setting(KEY_REMINDERS)
        .and_then(|s| serde_json::from_str::<Vec<LocalReminder>>(&s).ok())
        .unwrap_or_default()
}

fn save_reminders_bg(items: Vec<LocalReminder>) {
    spawn_bg(async move {
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(raw) = serde_json::to_string(&items) {
                api::db_set_setting(KEY_REMINDERS, &raw);
            }
        })
        .await;
    });
}

/// Ghi nhận tự động mọi đoạn văn bản người dùng copy trong Dalo vào lịch sử SQLCipher ở nền.
pub fn record_copied_text_bg(text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return;
    }
    let owned = trimmed.to_string();
    spawn_bg(async move {
        let _ = tokio::task::spawn_blocking(move || {
            let mut items = load_clipboard_sync();
            let was_pinned = items
                .iter()
                .find(|x| x.text == owned)
                .map(|x| x.pinned)
                .unwrap_or(false);
            items.retain(|x| x.text != owned);
            items.insert(
                0,
                ClipboardItem {
                    id: next_id(),
                    text: owned,
                    pinned: was_pinned,
                    created_ms: now_ms(),
                },
            );
            // Giữ tối đa MAX_CLIPBOARD_ITEMS (ưu tiên giữ các mục đã ghim).
            if items.len() > MAX_CLIPBOARD_ITEMS {
                let mut kept: Vec<ClipboardItem> = Vec::with_capacity(MAX_CLIPBOARD_ITEMS);
                for it in items {
                    if it.pinned || kept.len() < MAX_CLIPBOARD_ITEMS {
                        kept.push(it);
                    }
                }
                kept.truncate(MAX_CLIPBOARD_ITEMS);
                items = kept;
            }
            if let Ok(raw) = serde_json::to_string(&items) {
                api::db_set_setting(KEY_CLIPBOARD, &raw);
            }
        })
        .await;
    });
}

/// Nạp toàn bộ Clipboard + Reminders + Local Files từ SQLCipher vào `AppStore` (chạy nền).
pub fn refresh_all(store: Entity<AppStore>, cx: &mut App) {
    let (sess_gen, thread_names): (u64, HashMap<String, String>) = {
        let s = store.read(cx);
        let map = s
            .threads
            .iter()
            .map(|th| (th.id.clone(), th.name.clone()))
            .collect();
        (s.session_gen, map)
    };

    cx.spawn(async move |cx: &mut AsyncApp| {
        let loaded = spawn_bg(async move {
            tokio::task::spawn_blocking(move || {
                let clips = load_clipboard_sync();
                let mut rems = load_reminders_sync();
                rems.sort_by_key(|r| (r.done, r.due_at_ms));
                let mut files: Vec<ExplorerFileItem> = api::list_all_local_files()
                    .into_iter()
                    .filter(|f| Path::new(&f.local_path).is_file())
                    .map(|f| {
                        let name = if !f.file_name.trim().is_empty() {
                            f.file_name.clone()
                        } else {
                            Path::new(&f.local_path)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("file")
                                .to_string()
                        };
                        let cat = classify_file(&name, &f.kind);
                        let tname = thread_names
                            .get(&f.thread_id)
                            .cloned()
                            .unwrap_or_else(|| f.thread_id.clone());
                        ExplorerFileItem {
                            file_name: name,
                            local_path: f.local_path,
                            thread_id: f.thread_id,
                            thread_name: tname,
                            category: cat,
                            size_bytes: f.size_bytes,
                            downloaded_at: f.downloaded_at,
                        }
                    })
                    .collect();
                files.sort_by(|a, b| b.downloaded_at.cmp(&a.downloaded_at));
                (clips, rems, files)
            })
            .await
            .ok()
        })
        .await
        .ok()
        .flatten();

        if let Some((clips, rems, files)) = loaded {
            cx.update(|cx| {
                store.update(cx, |s, cx| {
                    if s.session_gen != sess_gen {
                        return;
                    }
                    s.clipboard_items = clips;
                    s.local_reminders = rems;
                    s.explorer_files = files;
                    s.prod_loaded_gen = sess_gen;
                    cx.notify();
                });
            });
        }
    })
    .detach();
}

pub fn add_clipboard_manual(store: &Entity<AppStore>, text: String, cx: &mut App) {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    store.update(cx, |s, cx| {
        let was_pinned = s
            .clipboard_items
            .iter()
            .find(|x| x.text == trimmed)
            .map(|x| x.pinned)
            .unwrap_or(false);
        s.clipboard_items.retain(|x| x.text != trimmed);
        s.clipboard_items.insert(
            0,
            ClipboardItem {
                id: next_id(),
                text: trimmed,
                pinned: was_pinned,
                created_ms: now_ms(),
            },
        );
        s.clipboard_items.truncate(MAX_CLIPBOARD_ITEMS);
        save_clipboard_bg(s.clipboard_items.clone());
        cx.notify();
    });
}

pub fn toggle_pin_clipboard(store: &Entity<AppStore>, id: u64, cx: &mut App) {
    store.update(cx, |s, cx| {
        if let Some(it) = s.clipboard_items.iter_mut().find(|x| x.id == id) {
            it.pinned = !it.pinned;
        }
        s.clipboard_items
            .sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.created_ms.cmp(&a.created_ms)));
        save_clipboard_bg(s.clipboard_items.clone());
        cx.notify();
    });
}

pub fn delete_clipboard(store: &Entity<AppStore>, id: u64, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.clipboard_items.retain(|x| x.id != id);
        save_clipboard_bg(s.clipboard_items.clone());
        cx.notify();
    });
}

pub fn add_reminder(
    store: &Entity<AppStore>,
    title: String,
    due_at_ms: i64,
    thread: Option<(String, String)>,
    cx: &mut App,
) {
    let clean = title.trim().to_string();
    if clean.is_empty() {
        return;
    }
    let (tid, tname) = thread.unwrap_or_default();
    store.update(cx, |s, cx| {
        let lang = s.lang();
        s.local_reminders.push(LocalReminder {
            id: next_id(),
            title: clean,
            thread_id: tid,
            thread_name: tname,
            due_at_ms,
            done: false,
            notified: false,
            created_ms: now_ms(),
        });
        s.local_reminders.sort_by_key(|r| (r.done, r.due_at_ms));
        s.prod_reminder_thread = None;
        save_reminders_bg(s.local_reminders.clone());
        s.show_toast(t(lang, "Đã tạo nhắc việc", "Reminder scheduled"), false, cx);
    });
}

pub fn toggle_reminder_done(store: &Entity<AppStore>, id: u64, cx: &mut App) {
    store.update(cx, |s, cx| {
        if let Some(r) = s.local_reminders.iter_mut().find(|x| x.id == id) {
            r.done = !r.done;
        }
        s.local_reminders.sort_by_key(|r| (r.done, r.due_at_ms));
        save_reminders_bg(s.local_reminders.clone());
        cx.notify();
    });
}

pub fn delete_reminder(store: &Entity<AppStore>, id: u64, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.local_reminders.retain(|x| x.id != id);
        save_reminders_bg(s.local_reminders.clone());
        cx.notify();
    });
}

/// Mở thư mục chứa tệp trên Windows/macOS/Linux.
pub fn open_containing_folder(file_path: &str) {
    let p = Path::new(file_path);
    if let Some(parent) = p.parent() {
        crate::app::open_local(&parent.to_string_lossy());
    }
}

/// Vòng lặp nền nhẹ (30s/lần) kiểm tra nhắc việc đến hạn — 0 truy vấn SQLite nếu không có nhắc việc đến hạn.
pub fn start_reminder_loop(store: Entity<AppStore>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| loop {
        cx.background_executor()
            .timer(Duration::from_secs(30))
            .await;
        let now = now_ms();
        let (has_due, sess_gen) = cx.update(|cx| {
            let s = store.read(cx);
            if !s.logged_in || s.local_reminders.is_empty() {
                return (false, s.session_gen);
            }
            let due = s
                .local_reminders
                .iter()
                .any(|r| !r.done && !r.notified && r.due_at_ms > 0 && r.due_at_ms <= now);
            (due, s.session_gen)
        });
        if !has_due {
            continue;
        }
        let fired = spawn_bg(async {
            tokio::task::spawn_blocking(|| {
                let mut rems = load_reminders_sync();
                let now = now_ms();
                let mut due: Vec<LocalReminder> = Vec::new();
                let mut changed = false;
                for r in &mut rems {
                    if !r.done && !r.notified && r.due_at_ms > 0 && r.due_at_ms <= now {
                        r.notified = true;
                        due.push(r.clone());
                        changed = true;
                    }
                }
                if changed {
                    if let Ok(raw) = serde_json::to_string(&rems) {
                        api::db_set_setting(KEY_REMINDERS, &raw);
                    }
                }
                (due, rems)
            })
            .await
            .ok()
        })
        .await
        .ok()
        .flatten();

        if let Some((due_list, updated_all)) = fired {
            if !due_list.is_empty() {
                cx.update(|cx| {
                    store.update(cx, |s, cx| {
                        if s.session_gen != sess_gen {
                            return;
                        }
                        s.local_reminders = updated_all;
                        let first = &due_list[0];
                        let body = if first.thread_name.is_empty() {
                            first.title.clone()
                        } else {
                            format!("{} · {}", first.thread_name, first.title)
                        };
                        system::notify_incoming(system::IncomingMessage {
                            thread_id: first.thread_id.clone(),
                            thread_name: "Nhắc việc Dalo".to_string(),
                            sender: first.thread_name.clone(),
                            text: first.title.clone(),
                            is_group: false,
                            mine: false,
                            muted: false,
                        });
                        s.show_toast(format!("Nhắc việc: {body}"), false, cx);
                    });
                });
            }
        }
    })
    .detach();
}
