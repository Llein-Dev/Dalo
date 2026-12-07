//! Widget dùng chung: ảnh remote, avatar, modal, toast, format thời gian.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use dioxus::prelude::*;
use time::format_description::FormatItem;
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

use crate::api;

pub const EMOJIS: &[&str] = &[
    "😀", "😄", "😁", "😆", "😅", "😂", "🙂", "😉", "😊", "😍", "🥰", "😘", "😋", "😎", "🤓", "🤔",
    "😐", "😴", "😢", "😭", "😡", "🤯", "🥳", "😇", "🤗", "🤭", "🫡", "🙃", "😌", "😏", "👍", "👎",
    "👏", "🙏", "🤝", "💪", "✌️", "👌", "🤙", "🫶", "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "💔",
    "💯", "🔥", "✨", "🎉", "🎁", "☕", "🍺", "🍜", "🌸", "🌙", "⭐", "✅",
];

const HM: &[FormatItem<'static>] = format_description!("[hour]:[minute]");
const DM: &[FormatItem<'static>] = format_description!("[day]/[month]");
const DMY: &[FormatItem<'static>] = format_description!("[day]/[month]/[year]");

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn local_offset() -> UtcOffset {
    static OFF: OnceLock<UtcOffset> = OnceLock::new();
    *OFF.get_or_init(|| UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC))
}

fn at(ts: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(ts / 1000)
        .ok()
        .map(|d| d.to_offset(local_offset()))
}

pub fn clock(ts: i64) -> String {
    at(ts).and_then(|d| d.format(HM).ok()).unwrap_or_default()
}

/// Ngày giờ đầy đủ `HH:MM:SS · dd/mm/yyyy` cho modal Thông tin tin nhắn.
pub fn full_datetime(ts: i64) -> String {
    if ts <= 0 {
        return "—".into();
    }
    let Some(d) = at(ts) else {
        return "—".into();
    };
    format!(
        "{:02}:{:02}:{:02} · {:02}/{:02}/{:04}",
        d.hour(),
        d.minute(),
        d.second(),
        d.day(),
        u8::from(d.month()),
        d.year()
    )
}

/// Giờ cho danh sách hội thoại: hôm nay → HH:MM, khác năm → dd/mm/yyyy.
pub fn thread_time(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let Some(d) = at(ts) else {
        return String::new();
    };
    let now = OffsetDateTime::now_utc().to_offset(local_offset());
    if d.date() == now.date() {
        d.format(HM).unwrap_or_default()
    } else if d.year() == now.year() {
        d.format(DM).unwrap_or_default()
    } else {
        d.format(DMY).unwrap_or_default()
    }
}

/// Nhãn ngăn cách ngày: Hôm nay / Hôm qua / dd/mm/yyyy.
pub fn day_label(ts: i64) -> String {
    let Some(d) = at(ts) else {
        return String::new();
    };
    let lang = crate::i18n::current();
    let now = OffsetDateTime::now_utc().to_offset(local_offset());
    let today = now.date();
    if d.date() == today {
        crate::i18n::t(lang, "Hôm nay", "Today").into()
    } else if d.date() == today.previous_day().unwrap_or(today) {
        crate::i18n::t(lang, "Hôm qua", "Yesterday").into()
    } else if d.year() == now.year() {
        d.format(DM).unwrap_or_default()
    } else {
        d.format(DMY).unwrap_or_default()
    }
}

pub fn fmt_size(bytes: i64) -> String {
    if bytes <= 0 {
        return String::new();
    }
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", b / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn presence_text(presence: &str) -> &'static str {
    let lang = crate::i18n::current();
    match presence {
        "online" | "1" => crate::i18n::t(lang, "Đang hoạt động", "Online"),
        "Vừa mới truy cập" => crate::i18n::t(lang, "Vừa mới truy cập", "Just seen"),
        "offline" | "0" => "",
        _ => "",
    }
}

/// ngày theo giờ máy (y, m, d) — khoá so sánh "cùng ngày" cho divider.
pub fn day_of(ts: i64) -> (i32, u32, u32) {
    match at(ts) {
        Some(d) => (d.year(), d.month() as u32, d.day() as u32),
        None => (0, 0, 0),
    }
}

/// Nhãn thay thế khi tin không phải text thuần.
pub fn is_placeholder_text(text: &str) -> bool {
    matches!(
        text.trim(),
        "" | "[Ảnh]"
            | "[Hình ảnh]"
            | "[GIF]"
            | "[Sticker]"
            | "[Video]"
            | "[Tệp]"
            | "[Tin nhắn thoại]"
            | "[Vị trí]"
            | "[Tin nhắn]"
            | "[Danh thiếp]"
    )
}

/// Chữ cái đầu cho avatar fallback theo chuẩn Zalo (`initial()` của
/// `Zalo Linux/src/lib/utils/format.ts`): ký tự đầu **tên** (từ cuối cùng —
/// tên tiếng Việt), in hoa; tên rỗng → `?`.
pub fn initial_of(name: &str) -> String {
    let t = name.trim();
    if t.is_empty() {
        return "?".to_string();
    }
    let parts: Vec<&str> = t.split_whitespace().collect();
    let last = parts.last().copied().unwrap_or("?");
    let ch = last
        .chars()
        .find(|c| c.is_alphanumeric())
        .or_else(|| t.chars().find(|c| c.is_alphanumeric()))
        .unwrap_or('?');
    ch.to_uppercase().collect()
}

/// Fallback avatar theo loại thread: OA không có ảnh → glyph "OA" riêng
/// (không lấy chữ cái đầu tên OA — dễ lẫn người), nhóm/người → chữ cái đầu
/// tên như Zalo. Thuần để test + dùng chung bởi `Avatar`.
pub fn avatar_fallback_text(name: &str, oa: bool) -> String {
    if oa {
        "OA".to_string()
    } else {
        initial_of(name)
    }
}

// ---------------------------------------------------------------------------
// Icon: bộ nét mảnh, một hệ duy nhất
// ---------------------------------------------------------------------------

fn svg_wrap(size: u32, body: Element) -> Element {
    let s = size.to_string();
    rsx! {
        svg {
            width: "{s}",
            height: "{s}",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.7",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            {body}
        }
    }
}

#[component]
pub fn Icon(name: String, size: u32) -> Element {
    match name.as_str() {
        "search" => svg_wrap(
            size,
            rsx! {
                circle { cx: "11", cy: "11", r: "7" }
                line { x1: "21", y1: "21", x2: "16.65", y2: "16.65" }
            },
        ),
        "smile" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "9" }
                path { d: "M8 14s1.5 2 4 2 4-2 4-2" }
                line { x1: "9", y1: "9", x2: "9.01", y2: "9" }
                line { x1: "15", y1: "9", x2: "15.01", y2: "9" }
            },
        ),
        "sticker" => svg_wrap(
            size,
            rsx! {
                path { d: "M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" }
                path { d: "M14 3v6h6" }
                circle { cx: "9", cy: "14", r: "1.4" }
            },
        ),
        "clip" => svg_wrap(
            size,
            rsx! {
                path { d: "M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" }
            },
        ),
        "send" => svg_wrap(
            size,
            rsx! {
                path { d: "M22 2L11 13" }
                path { d: "M22 2l-7 20-4-9-9-4 20-7z" }
            },
        ),
        "info" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "9" }
                line { x1: "12", y1: "16", x2: "12", y2: "12" }
                line { x1: "12", y1: "8", x2: "12.01", y2: "8" }
            },
        ),
        "eye" => svg_wrap(
            size,
            rsx! {
                path { d: "M2 12s3.8-7 10-7 10 7 10 7-3.8 7-10 7-10-7-10-7z" }
                circle { cx: "12", cy: "12", r: "3" }
            },
        ),
        "close" => svg_wrap(
            size,
            rsx! {
                line { x1: "18", y1: "6", x2: "6", y2: "18" }
                line { x1: "6", y1: "6", x2: "18", y2: "18" }
            },
        ),
        "pin" => svg_wrap(
            size,
            rsx! {
                path { d: "M9 4h6l-1 6 3 3H7l3-3-1-6z" }
                line { x1: "12", y1: "13", x2: "12", y2: "20" }
            },
        ),
        "mute" => svg_wrap(
            size,
            rsx! {
                polygon { points: "11 5 6 9 2 9 2 15 6 15 11 19 11 5" }
                line { x1: "22", y1: "9", x2: "16", y2: "15" }
                line { x1: "16", y1: "9", x2: "22", y2: "15" }
            },
        ),
        "star" => svg_wrap(
            size,
            rsx! {
                polygon { points: "12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2" }
            },
        ),
        "heart" => svg_wrap(
            size,
            rsx! {
                path { d: "M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z" }
            },
        ),
        "forward" => svg_wrap(
            size,
            rsx! {
                path { d: "M15 17l5-5-5-5" }
                path { d: "M4 18v-2a4 4 0 0 1 4-4h12" }
            },
        ),
        "undo" => svg_wrap(
            size,
            rsx! {
                path { d: "M9 14L4 9l5-5" }
                path { d: "M4 9h10a6 6 0 0 1 0 12h-3" }
            },
        ),
        "trash" => svg_wrap(
            size,
            rsx! {
                path { d: "M3 6h18" }
                path { d: "M8 6V4h8v2" }
                path { d: "M19 6l-1 14H6L5 6" }
                line { x1: "10", y1: "11", x2: "10", y2: "17" }
                line { x1: "14", y1: "11", x2: "14", y2: "17" }
            },
        ),
        "image-off" => svg_wrap(
            size,
            rsx! {
                rect { x: "3", y: "3", width: "18", height: "18", rx: "2", ry: "2" }
                circle { cx: "8.5", cy: "8.5", r: "1.5" }
                path { d: "M21 15l-5-5L5 21" }
            },
        ),
        "logout" => svg_wrap(
            size,
            rsx! {
                path { d: "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4" }
                path { d: "M16 17l5-5-5-5" }
                line { x1: "21", y1: "12", x2: "9", y2: "12" }
            },
        ),
        "download" => svg_wrap(
            size,
            rsx! {
                path { d: "M12 3v12" }
                path { d: "M7 10l5 5 5-5" }
                path { d: "M5 21h14a2 2 0 0 0 2-2v-3" }
            },
        ),
        "check" => svg_wrap(
            size,
            rsx! {
                path { d: "M20 6L9 17l-5-5" }
            },
        ),
        "check-double" => svg_wrap(
            size,
            rsx! {
                path { d: "M18 6L7 17l-5-5" }
                path { d: "M22 10l-7.5 7.5L13 16" }
            },
        ),
        "image" => svg_wrap(
            size,
            rsx! {
                rect { x: "3", y: "3", width: "18", height: "18", rx: "2" }
                circle { cx: "8.5", cy: "8.5", r: "1.5" }
                path { d: "M21 15l-5-5L5 21" }
            },
        ),
        "file" => svg_wrap(
            size,
            rsx! {
                path { d: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" }
                path { d: "M14 2v6h6" }
                line { x1: "8", y1: "13", x2: "16", y2: "13" }
                line { x1: "8", y1: "17", x2: "14", y2: "17" }
            },
        ),
        "mic" => svg_wrap(
            size,
            rsx! {
                rect { x: "9", y: "2", width: "6", height: "11", rx: "3" }
                path { d: "M5 10a7 7 0 0 0 14 0" }
                line { x1: "12", y1: "19", x2: "12", y2: "22" }
            },
        ),
        "pin-map" => svg_wrap(
            size,
            rsx! {
                path { d: "M21 10c0 7-9 13-9 13s-9-6-9-13a9 9 0 0 1 18 0z" }
                circle { cx: "12", cy: "10", r: "3" }
            },
        ),
        "link" => svg_wrap(
            size,
            rsx! {
                path { d: "M10 13a5 5 0 0 0 7.07 0l3-3a5 5 0 0 0-7.07-7.07L11 5" }
                path { d: "M14 11a5 5 0 0 0-7.07 0l-3 3a5 5 0 0 0 7.07 7.07L13 19" }
            },
        ),
        "play" => svg_wrap(
            size,
            rsx! {
                polygon { points: "6 3 20 12 6 21 6 3" }
            },
        ),
        "minus" => svg_wrap(
            size,
            rsx! {
                line { x1: "5", y1: "12", x2: "19", y2: "12" }
            },
        ),
        // Mở ngoài: ô + mũi tên chéo ra ngoài (external-link).
        "external" => svg_wrap(
            size,
            rsx! {
                path { d: "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" }
                polyline { points: "15 3 21 3 21 9" }
                line { x1: "10", y1: "14", x2: "21", y2: "3" }
            },
        ),
        "message" => svg_wrap(
            size,
            rsx! {
                path { d: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" }
            },
        ),
        "users" => svg_wrap(
            size,
            rsx! {
                path { d: "M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2" }
                circle { cx: "9", cy: "7", r: "4" }
                path { d: "M23 21v-2a4 4 0 0 0-3-3.87" }
                path { d: "M16 3.13a4 4 0 0 1 0 7.75" }
            },
        ),
        "chevron-up" => svg_wrap(
            size,
            rsx! {
                polyline { points: "18 15 12 9 6 15" }
            },
        ),
        "chevron-down" => svg_wrap(
            size,
            rsx! {
                polyline { points: "6 9 12 15 18 9" }
            },
        ),
        "chevron-left" => svg_wrap(
            size,
            rsx! {
                polyline { points: "15 6 9 12 15 18" }
            },
        ),
        "chevron-right" => svg_wrap(
            size,
            rsx! {
                polyline { points: "9 6 15 12 9 18" }
            },
        ),
        "bell" => svg_wrap(
            size,
            rsx! {
                path { d: "M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9" }
                path { d: "M13.73 21a2 2 0 0 1-3.46 0" }
            },
        ),
        "reply" => svg_wrap(
            size,
            rsx! {
                path { d: "M15 14l5-5-5-5" }
                path { d: "M20 9H10a6 6 0 0 0 0 12h3" }
            },
        ),
        "plus" => svg_wrap(
            size,
            rsx! {
                line { x1: "12", y1: "5", x2: "12", y2: "19" }
                line { x1: "5", y1: "12", x2: "19", y2: "12" }
            },
        ),
        "minimize" => svg_wrap(
            size,
            rsx! {
                line { x1: "5", y1: "12", x2: "19", y2: "12" }
            },
        ),
        "maximize" => svg_wrap(
            size,
            rsx! {
                rect { x: "5", y: "5", width: "14", height: "14", rx: "1" }
            },
        ),
        "settings" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "3" }
                path { d: "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.02.63.4 1.2 1 1.51H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" }
            },
        ),
        "refresh" => svg_wrap(
            size,
            rsx! {
                path { d: "M21 12a9 9 0 1 1-2.64-6.36" }
                polyline { points: "21 3 21 9 15 9" }
            },
        ),
        "phone" => svg_wrap(
            size,
            rsx! {
                path { d: "M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6A19.79 19.79 0 0 1 2.08 4.18 2 2 0 0 1 4.06 2h3a2 2 0 0 1 2 1.72c.13.96.36 1.9.7 2.81a2 2 0 0 1-.45 2.11L8 10a16 16 0 0 0 6 6l1.36-1.31a2 2 0 0 1 2.11-.45c.91.34 1.85.57 2.81.7A2 2 0 0 1 22 16.92z" }
            },
        ),
        "video" => svg_wrap(
            size,
            rsx! {
                rect { x: "2", y: "6", width: "14", height: "12", rx: "2" }
                path { d: "M22 8l-6 4 6 4V8z" }
            },
        ),
        "more" => svg_wrap(
            size,
            rsx! {
                circle { cx: "5", cy: "12", r: "1" }
                circle { cx: "12", cy: "12", r: "1" }
                circle { cx: "19", cy: "12", r: "1" }
            },
        ),
        "copy" => svg_wrap(
            size,
            rsx! {
                rect { x: "9", y: "9", width: "13", height: "13", rx: "2" }
                path { d: "M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" }
            },
        ),
        // --- icons mới cho layout parity (đồng bộ nét mảnh 24×24) ---
        "chat" => svg_wrap(
            size,
            rsx! {
                path { d: "M21 12a8 8 0 0 1-8 8H7l-4 3V12a8 8 0 0 1 8-8h2a8 8 0 0 1 8 8Z" }
            },
        ),
        "share" => svg_wrap(
            size,
            rsx! {
                path { d: "M15 7l5 5-5 5" }
                path { d: "M20 12h-9a7 7 0 0 0-7 7v1" }
            },
        ),
        "double-check" => svg_wrap(
            size,
            rsx! {
                path { d: "M2 12l4 4 7-8" }
                path { d: "M11 15l1.5 1.5 7.5-8.5" }
            },
        ),
        "warn" | "alert" => svg_wrap(
            size,
            rsx! {
                path { d: "M12 3l10 17H2L12 3z" }
                line { x1: "12", y1: "10", x2: "12", y2: "14" }
                line { x1: "12", y1: "17", x2: "12.01", y2: "17" }
            },
        ),
        "clock" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "8.5" }
                path { d: "M12 7v5l3.5 2" }
            },
        ),
        "down" => svg_wrap(
            size,
            rsx! {
                path { d: "M12 5v14" }
                path { d: "M6 13l6 6 6-6" }
            },
        ),
        "detail" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "8.5" }
                path { d: "M12 11v5" }
                circle { cx: "12", cy: "8", r: "0.6" }
            },
        ),
        "save" => svg_wrap(
            size,
            rsx! {
                path { d: "M5 4h11l3 3v13H5V4z" }
                path { d: "M15 4v4h4" }
            },
        ),
        "select" => svg_wrap(
            size,
            rsx! {
                path { d: "M8 6h13M8 12h13M8 18h13" }
                path { d: "M3 6h.5M3 12h.5M3 18h.5" }
            },
        ),
        "add-member" => svg_wrap(
            size,
            rsx! {
                circle { cx: "10", cy: "8", r: "3.2" }
                path { d: "M4 20c.6-3.4 3-5.2 6-5.2s5.4 1.8 6 5.2" }
                path { d: "M18 6v6M15 9h6" }
            },
        ),
        "group" => svg_wrap(
            size,
            rsx! {
                circle { cx: "9", cy: "8", r: "3" }
                circle { cx: "17", cy: "10", r: "2.4" }
                path { d: "M3.5 19c.5-3 2.6-4.6 5.5-4.6 1.2 0 2.3.3 3.2.9" }
                path { d: "M14 19c.4-2.4 2-3.7 4-3.7" }
            },
        ),
        "sort" => svg_wrap(
            size,
            rsx! {
                path { d: "M6 9h12M6 15h12" }
            },
        ),
        // --- icons shell parity (Rail tabs + sidebar header) ---
        "cloud" => svg_wrap(
            size,
            rsx! {
                path { d: "M17.5 19a4.5 4.5 0 0 0 .42-8.98A6.5 6.5 0 0 0 5.4 12.6 3.8 3.8 0 0 0 6.2 19h11.3z" }
            },
        ),
        "tools" => svg_wrap(
            size,
            rsx! {
                path { d: "M14.7 6.3a4.2 4.2 0 0 0-5.6 5.6L4 17v3h3l5.1-5.1a4.2 4.2 0 0 0 5.6-5.6l-2.5 2.5-2.6-.7-.7-2.6 2.8-2.2z" }
            },
        ),
        "tasks" => svg_wrap(
            size,
            rsx! {
                rect { x: "4", y: "4", width: "16", height: "16", rx: "3" }
                path { d: "M8.5 10l1.8 1.8L14 8.2" }
                path { d: "M8.5 15.5h7" }
            },
        ),
        "bank" => svg_wrap(
            size,
            rsx! {
                path { d: "M3 9.5L12 4l9 5.5H3z" }
                path { d: "M5 10v7M9.5 10v7M14.5 10v7M19 10v7" }
                path { d: "M3 19h18" }
            },
        ),
        "contact" => svg_wrap(
            size,
            rsx! {
                rect { x: "3", y: "5", width: "18", height: "14", rx: "2.5" }
                circle { cx: "9", cy: "11", r: "2" }
                path { d: "M6.2 15.5c.6-1.4 1.6-2 2.8-2s2.2.6 2.8 2" }
                path { d: "M14.5 10h4M14.5 13.5h3" }
            },
        ),
        "user-plus" => svg_wrap(
            size,
            rsx! {
                circle { cx: "10", cy: "8", r: "3.2" }
                path { d: "M4 20c.6-3.4 3-5.2 6-5.2s5.4 1.8 6 5.2" }
                path { d: "M18 6v6M15 9h6" }
            },
        ),
        "restore" => svg_wrap(
            size,
            rsx! {
                path { d: "M9 14L4 9l5-5" }
                path { d: "M4 9h10a6 6 0 0 1 0 12h-4" }
            },
        ),
        "eye-off" => svg_wrap(
            size,
            rsx! {
                path { d: "M17.94 17.94A10.5 10.5 0 0 1 12 19.5C5.5 19.5 2 12 2 12a19.7 19.7 0 0 1 4.13-5.06" }
                path { d: "M9.9 4.24A9.6 9.6 0 0 1 12 4.5c6.5 0 10 7.5 10 7.5a19.8 19.8 0 0 1-2.16 3.19" }
                path { d: "M14.12 14.12a3 3 0 1 1-4.24-4.24" }
                line { x1: "3", y1: "3", x2: "21", y2: "21" }
            },
        ),
        "studio" => svg_wrap(
            size,
            rsx! {
                path { d: "M12 3l1.9 4.1L18 9l-4.1 1.9L12 15l-1.9-4.1L6 9l4.1-1.9L12 3z" }
                path { d: "M19 15l.9 2.1L22 18l-2.1.9L19 21l-.9-2.1L16 18l2.1-.9L19 15z" }
                path { d: "M5 17l.6 1.4L7 19l-1.4.6L5 21l-.6-1.4L3 19l1.4-.6L5 17z" }
            },
        ),
        "thumbs-up" => svg_wrap(
            size,
            rsx! {
                path { d: "M7 10v11" }
                path { d: "M15 5.88L14 10h5.83a2 2 0 0 1 1.92 2.56l-2.33 8A2 2 0 0 1 17.5 22H4a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2h2.76a2 2 0 0 0 1.79-1.11L12 2a3.13 3.13 0 0 1 3 3.88z" }
            },
        ),
        "pause" => svg_wrap(
            size,
            rsx! {
                rect { x: "6", y: "4", width: "4", height: "16", rx: "1" }
                rect { x: "14", y: "4", width: "4", height: "16", rx: "1" }
            },
        ),
        "clipboard" => svg_wrap(
            size,
            rsx! {
                rect { x: "9", y: "2", width: "6", height: "4", rx: "1" }
                path { d: "M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2" }
            },
        ),
        "mic-off" => svg_wrap(
            size,
            rsx! {
                line { x1: "2", y1: "2", x2: "22", y2: "22" }
                path { d: "M18.89 13.23A7.12 7.12 0 0 0 19 12v-2" }
                path { d: "M5 10v2a7 7 0 0 0 12 5" }
                path { d: "M15 9.34V5a3 3 0 0 0-5.68-1.33" }
                path { d: "M9 9v3a3 3 0 0 0 5.12 2.12" }
                line { x1: "12", y1: "19", x2: "12", y2: "22" }
            },
        ),
        "video-off" => svg_wrap(
            size,
            rsx! {
                path { d: "M10.66 6H14a2 2 0 0 1 2 2v2.34l1 1L22 8v8" }
                path { d: "M16 16a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h2" }
                line { x1: "2", y1: "2", x2: "22", y2: "22" }
            },
        ),
        "phone-off" => rsx! {
            svg {
                width: "{size}",
                height: "{size}",
                view_box: "0 0 24 24",
                fill: "currentColor",
                path { d: "M12 9c-3.9 0-7.43 1.44-10.14 3.81-.38.33-.42.9-.08 1.28l2.14 2.4c.31.35.84.4 1.21.12.88-.67 1.86-1.2 2.91-1.57.42-.15.7-.54.7-.99V11.6c1.05-.35 2.17-.54 3.26-.54s2.21.19 3.26.54v2.45c0 .45.28.84.7.99 1.05.37 2.03.9 2.91 1.57.37.28.9.23 1.21-.12l2.14-2.4c.34-.38.3-.95-.08-1.28C19.43 10.44 15.9 9 12 9z" }
            }
        },
        "screen-share" => svg_wrap(
            size,
            rsx! {
                rect { x: "2", y: "3", width: "20", height: "14", rx: "2" }
                line { x1: "8", y1: "21", x2: "16", y2: "21" }
                line { x1: "12", y1: "17", x2: "12", y2: "21" }
                polyline { points: "9 10 12 7 15 10" }
                line { x1: "12", y1: "7", x2: "12", y2: "14" }
            },
        ),
        "restore-win" => svg_wrap(
            size,
            rsx! {
                rect { x: "4", y: "8", width: "12", height: "12", rx: "2" }
                path { d: "M8 8V6a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-2" }
            },
        ),
        "speaker" => svg_wrap(
            size,
            rsx! {
                polygon { points: "11 5 6 9 2 9 2 15 6 15 11 19 11 5" }
                path { d: "M15.54 8.46a5 5 0 0 1 0 7.07" }
                path { d: "M19.07 4.93a10 10 0 0 1 0 14.14" }
            },
        ),
        "layout-grid" => svg_wrap(
            size,
            rsx! {
                rect { x: "3", y: "3", width: "7", height: "7", rx: "1.5" }
                rect { x: "14", y: "3", width: "7", height: "7", rx: "1.5" }
                rect { x: "3", y: "14", width: "7", height: "7", rx: "1.5" }
                rect { x: "14", y: "14", width: "7", height: "7", rx: "1.5" }
            },
        ),
        "layout-speaker" => svg_wrap(
            size,
            rsx! {
                rect { x: "3", y: "4", width: "12", height: "16", rx: "2" }
                rect { x: "17", y: "4", width: "4", height: "7", rx: "1" }
                rect { x: "17", y: "13", width: "4", height: "7", rx: "1" }
            },
        ),
        "sliders" => svg_wrap(
            size,
            rsx! {
                line { x1: "4", y1: "21", x2: "4", y2: "14" }
                line { x1: "4", y1: "10", x2: "4", y2: "3" }
                line { x1: "12", y1: "21", x2: "12", y2: "12" }
                line { x1: "12", y1: "8", x2: "12", y2: "3" }
                line { x1: "20", y1: "21", x2: "20", y2: "16" }
                line { x1: "20", y1: "12", x2: "20", y2: "3" }
                line { x1: "2", y1: "14", x2: "6", y2: "14" }
                line { x1: "10", y1: "8", x2: "14", y2: "8" }
                line { x1: "18", y1: "16", x2: "22", y2: "16" }
            },
        ),
        "shield" => svg_wrap(
            size,
            rsx! {
                path { d: "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" }
            },
        ),
        "zap" => svg_wrap(
            size,
            rsx! {
                polygon { points: "13 2 3 14 12 14 11 22 21 10 12 10 13 2" }
            },
        ),
        "sun" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "4" }
                line { x1: "12", y1: "2", x2: "12", y2: "4.5" }
                line { x1: "12", y1: "19.5", x2: "12", y2: "22" }
                line { x1: "4.93", y1: "4.93", x2: "6.7", y2: "6.7" }
                line { x1: "17.3", y1: "17.3", x2: "19.07", y2: "19.07" }
                line { x1: "2", y1: "12", x2: "4.5", y2: "12" }
                line { x1: "19.5", y1: "12", x2: "22", y2: "12" }
                line { x1: "4.93", y1: "19.07", x2: "6.7", y2: "17.3" }
                line { x1: "17.3", y1: "6.7", x2: "19.07", y2: "4.93" }
            },
        ),
        "moon" => svg_wrap(
            size,
            rsx! {
                path { d: "M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" }
            },
        ),
        "monitor" => svg_wrap(
            size,
            rsx! {
                rect { x: "2", y: "3", width: "20", height: "14", rx: "2" }
                line { x1: "8", y1: "21", x2: "16", y2: "21" }
                line { x1: "12", y1: "17", x2: "12", y2: "21" }
            },
        ),
        "edit" => svg_wrap(
            size,
            rsx! {
                path { d: "M12 20h9" }
                path { d: "M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z" }
            },
        ),
        "camera" => svg_wrap(
            size,
            rsx! {
                path { d: "M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z" }
                circle { cx: "12", cy: "13", r: "3" }
            },
        ),
        "calendar" => svg_wrap(
            size,
            rsx! {
                rect { x: "3", y: "4", width: "18", height: "18", rx: "2" }
                line { x1: "16", y1: "2", x2: "16", y2: "6" }
                line { x1: "8", y1: "2", x2: "8", y2: "6" }
                line { x1: "3", y1: "10", x2: "21", y2: "10" }
            },
        ),
        "user" => svg_wrap(
            size,
            rsx! {
                path { d: "M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2" }
                circle { cx: "12", cy: "7", r: "4" }
            },
        ),
        "user-x" => svg_wrap(
            size,
            rsx! {
                path { d: "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" }
                circle { cx: "9", cy: "7", r: "4" }
                line { x1: "17", y1: "8", x2: "22", y2: "13" }
                line { x1: "22", y1: "8", x2: "17", y2: "13" }
            },
        ),
        "user-question" | "users-stranger" => svg_wrap(
            size,
            rsx! {
                path { d: "M15 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" }
                circle { cx: "8.5", cy: "7", r: "3.5" }
                path { d: "M17 8.5a2.2 2.2 0 0 1 4.2.7c0 1.4-2.1 2-2.1 3" }
                line { x1: "19.1", y1: "15.2", x2: "19.11", y2: "15.2" }
            },
        ),
        "ban" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "9" }
                line { x1: "5.6", y1: "5.6", x2: "18.4", y2: "18.4" }
            },
        ),
        "bell-off" => svg_wrap(
            size,
            rsx! {
                path { d: "M8.7 3A6 6 0 0 1 18 8a21.3 21.3 0 0 0 .6 5" }
                path { d: "M17 17H3s3-2 3-9a4.67 4.67 0 0 1 .3-1.7" }
                path { d: "M10.3 21a1.94 1.94 0 0 0 3.4 0" }
                line { x1: "2", y1: "2", x2: "22", y2: "22" }
            },
        ),
        "globe" => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "9" }
                line { x1: "3", y1: "12", x2: "21", y2: "12" }
                path { d: "M12 3a13.5 13.5 0 0 1 3.6 9 13.5 13.5 0 0 1-3.6 9 13.5 13.5 0 0 1-3.6-9A13.5 13.5 0 0 1 12 3z" }
            },
        ),
        _ => svg_wrap(
            size,
            rsx! {
                circle { cx: "12", cy: "12", r: "9" }
            },
        ),
    }
}

// ---------------------------------------------------------------------------
// Logo
// ---------------------------------------------------------------------------

pub fn logo_uri() -> &'static str {
    static LOGO: OnceLock<String> = OnceLock::new();
    LOGO.get_or_init(|| {
        use base64::Engine;
        let bytes = include_bytes!("../../assets/zalux.png");
        let mut out = String::from("data:image/png;base64,");
        base64::engine::general_purpose::STANDARD.encode_string(bytes, &mut out);
        out
    })
}

#[component]
pub fn Logo(size: u32, class: String) -> Element {
    let src = logo_uri();
    let style = format!("width:{size}px;height:{size}px");
    rsx! {
        img {
            class: "{class}",
            src: "{src}",
            style: "{style}",
            alt: "Zalux",
            draggable: "false",
        }
    }
}

// ---------------------------------------------------------------------------
// Ảnh remote → data URI
// ---------------------------------------------------------------------------

#[component]
pub fn Img(
    src: String,
    class: String,
    width: u32,
    fallback: String,
#[props(default)]
    on_error: Option<EventHandler<()>>,
    // Avatar dùng: khi đang tải hiện ngay chữ cái đầu thay vì spinner —
    // không nhấp nháy giữa "trống → ảnh".
    #[props(default = false)]
    initial_pending: bool,
) -> Element {
    let mut direct_failed = use_signal(|| false);
    let mut reported = use_signal(|| false);
    let res = use_resource(use_reactive!(|src, width| {
        let src = src.clone();
        async move { api::image_data_uri(&src, width).await }
    }));

    // Báo lỗi cho caller (banner 404 → fallback block image, v.v.): resource
    // xong với None = lỗi → fire `on_error` đúng MỘT lần; thành công → reset
    // cờ. Caller đổi src cần báo lại → gắn `key: "{src}"` để component remount.
    use_effect(move || {
        let state = res.read().as_ref().map(|x| x.is_none());
        match state {
            Some(true) if !*reported.peek() => {
                reported.set(true);
                if let Some(cb) = on_error.as_ref() {
                    cb.call(());
                }
            }
            Some(false) if *reported.peek() => {
                reported.set(false);
            }
            _ => {}
        }
    });

    // GIF: cho WebKit tự tải URL gốc để giữ animation (thumbnail qua
    // gdk-pixbuf chỉ lấy khung đầu). is_gif_url bỏ query/fragment — đuôi
    // `.gif?v=1` vẫn là GIF.
    let is_gif = crate::ui::media::is_gif_url(&src);
    if is_gif && !*direct_failed.read() {
        return rsx! {
            img {
                class: "{class}",
                src: "{src}",
                loading: "lazy",
                draggable: "false",
                onerror: move |_| direct_failed.set(true),
            }
        };
    }

    let value = res.read();
    let uri = value.as_ref().and_then(|x| x.clone());
    let pending = value.is_none();
    match uri {
        Some(uri) => rsx! {
            img { class: "{class}", src: "{uri}", decoding: "async", draggable: "false" }
        },
        None => rsx! {
            div { class: "{class} img-ph",
                if pending {
                    if initial_pending && !fallback.is_empty() {
                        span { "{fallback}" }
                    } else {
                        span { class: "spin-dot" }
                    }
                } else if fallback.is_empty() {
                    span { class: "ph-empty-ico",
                        Icon { name: "image-off".to_string(), size: 22 }
                    }
                } else {
                    span { "{fallback}" }
                }
            }
        },
    }
}

#[component]
pub fn Avatar(
    src: String,
    name: String,
    size: u32,
    group: bool,
    /// OA thiếu ảnh → glyph "OA" thay chữ cái đầu tên.
    #[props(default = false)]
    oa: bool,
) -> Element {
    let initial = avatar_fallback_text(&name, oa);
    let title = name.trim().to_string();
    let style = format!(
        "width:{size}px;height:{size}px;min-width:{size}px;font-size:{}px",
        (size / 2).max(11)
    );
    let cls = if group { "avatar group" } else { "avatar" };
    rsx! {
        div { class: "{cls}", style: "{style}", title: "{title}",
            if src.is_empty() && name.trim().is_empty() && !oa {
                img { class: "avatar-logo", src: "{logo_uri()}", alt: "", draggable: "false" }
            } else if src.is_empty() {
                span { class: if oa { "avatar-oa" } else { "" }, "{initial}" }
            } else {
                Img {
                    src,
                    class: "avatar-img".to_string(),
                    width: size * 2,
                    fallback: initial,
                    initial_pending: true,
                }
            }
        }
    }
}

/// Nhãn sĩ số hiển thị ở ô thứ 4 của avatar nhóm xếp chồng (`stack-4`).
pub fn group_stack_count_label(member_count: i64, avatar_len: usize) -> String {
    let n = if member_count > 0 {
        member_count
    } else {
        avatar_len as i64
    };
    if n > 99 {
        "99+".to_string()
    } else {
        n.to_string()
    }
}

/// Avatar nhóm kiểu Zalo Web: nếu nhóm có ảnh riêng → `Avatar` chuẩn;
/// nếu chưa có ảnh riêng nhưng có ảnh thành viên → ghép vòng tròn chồng
/// (`stack-2` / `stack-3` / `stack-4` + ô số lượng thành viên).
#[component]
pub fn GroupAvatar(
    src: String,
    name: String,
    member_avatars: Vec<String>,
    member_count: i64,
    size: u32,
) -> Element {
    if !src.is_empty() {
        return rsx! {
            Avatar { src, name, size, group: true, oa: false }
        };
    }

    let avatars: Vec<String> = member_avatars
        .into_iter()
        .filter(|u| !u.trim().is_empty())
        .collect();
    if avatars.is_empty() {
        return rsx! {
            Avatar { src: String::new(), name, size, group: true, oa: false }
        };
    }

    let title = name.trim().to_string();
    let style = format!("width:{size}px;height:{size}px;min-width:{size}px");
    let fallback_ch = initial_of(&name);

    if member_count >= 4 || avatars.len() >= 4 {
        let count_lbl = group_stack_count_label(member_count, avatars.len());
        let cell_classes = ["gs-cell c1", "gs-cell c2", "gs-cell c3"];
        rsx! {
            div { class: "group-stack-av stack-4", style: "{style}", title: "{title}",
                for (idx, cls) in cell_classes.iter().enumerate() {
                    span { key: "gs4-{idx}", class: "{cls}",
                        if let Some(url) = avatars.get(idx) {
                            Img {
                                src: url.clone(),
                                class: "avatar-img".to_string(),
                                width: size,
                                fallback: fallback_ch.clone(),
                                initial_pending: true,
                            }
                        } else {
                            span { class: "img-ph", "{fallback_ch}" }
                        }
                    }
                }
                span { class: "gs-cell c4 gs-count", "{count_lbl}" }
            }
        }
    } else if avatars.len() == 3 || member_count == 3 {
        let cell_classes = ["gs-cell c1", "gs-cell c2", "gs-cell c3"];
        rsx! {
            div { class: "group-stack-av stack-3", style: "{style}", title: "{title}",
                for (idx, cls) in cell_classes.iter().enumerate() {
                    span { key: "gs3-{idx}", class: "{cls}",
                        if let Some(url) = avatars.get(idx) {
                            Img {
                                src: url.clone(),
                                class: "avatar-img".to_string(),
                                width: size,
                                fallback: fallback_ch.clone(),
                                initial_pending: true,
                            }
                        } else {
                            span { class: "img-ph", "{fallback_ch}" }
                        }
                    }
                }
            }
        }
    } else {
        let cell_classes = ["gs-cell c1", "gs-cell c2"];
        let show_slots = if member_count >= 2 { 2 } else { avatars.len().min(2) };
        rsx! {
            div { class: "group-stack-av stack-2", style: "{style}", title: "{title}",
                for idx in 0..show_slots {
                    span { key: "gs2-{idx}", class: "{cell_classes[idx]}",
                        if let Some(url) = avatars.get(idx) {
                            Img {
                                src: url.clone(),
                                class: "avatar-img".to_string(),
                                width: size,
                                fallback: fallback_ch.clone(),
                                initial_pending: true,
                            }
                        } else {
                            span { class: "img-ph", "{fallback_ch}" }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Modal / toast
// ---------------------------------------------------------------------------

#[component]
pub fn Modal(
    title: String,
    on_close: EventHandler<()>,
    #[props(default = false)] wide: bool,
    children: Element,
) -> Element {
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| on_close.call(()),
            div {
                class: if wide { "modal wide" } else { "modal" },
                onclick: move |e| e.stop_propagation(),
                header { class: "modal-head",
                    h3 { "{title}" }
                    button {
                        class: "icon-btn",
                        title: crate::i18n::tr("Đóng", "Close"),
                        onclick: move |_| on_close.call(()),
                        Icon { name: "close".to_string(), size: 15 }
                    }
                }
                div { class: "modal-body", {children} }
            }
        }
    }
}

#[component]
pub fn Toast(text: String, error: bool) -> Element {
    rsx! {
        div { class: if error { "toast error" } else { "toast" }, "{text}" }
    }
}

/// Một phân đoạn trong văn bản tin nhắn sau khi tách nhắc tên (`@user` / `@All`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MentionSegment {
    Text(String),
    Mention {
        text: String,
        uid: String,
        is_all: bool,
    },
}

fn utf16_to_byte_start(boundaries: &[(usize, usize)], u16_off: usize) -> Option<usize> {
    let total_u16 = boundaries.last().map(|x| x.0).unwrap_or(0);
    if u16_off >= total_u16 {
        return None;
    }
    match boundaries.binary_search_by_key(&u16_off, |&(u, _)| u) {
        Ok(i) => Some(boundaries[i].1),
        Err(i) => Some(boundaries[i.saturating_sub(1)].1),
    }
}

fn utf16_to_byte_end(boundaries: &[(usize, usize)], u16_off: usize) -> usize {
    let total_u16 = boundaries.last().map(|x| x.0).unwrap_or(0);
    let clamped = u16_off.min(total_u16);
    match boundaries.binary_search_by_key(&clamped, |&(u, _)| u) {
        Ok(i) => boundaries[i].1,
        Err(i) => boundaries
            .get(i)
            .or_else(|| boundaries.last())
            .map(|x| x.1)
            .unwrap_or(0),
    }
}

fn is_mention_boundary_before(text: &str, at_byte: usize) -> bool {
    if at_byte == 0 {
        return true;
    }
    match text[..at_byte].chars().next_back() {
        None => true,
        Some(ch) => !ch.is_alphanumeric() && ch != '_' && ch != '.',
    }
}

fn is_mention_boundary_after(text: &str, end_byte: usize) -> bool {
    if end_byte >= text.len() {
        return true;
    }
    match text[end_byte..].chars().next() {
        None => true,
        Some(ch) => !ch.is_alphanumeric() && ch != '_',
    }
}

/// Tách văn bản tin nhắn thành các đoạn văn bản thường và thẻ `@mention`.
///
/// 1. Ưu tiên mảng `mentions` (offset UTF-16 `pos`/`len` của Zalo), chuyển đổi an toàn sang
///    byte index UTF-8 (không bao giờ panic với tiếng Việt nhiều byte, surrogate pair emoji,
///    hoặc offset vượt biên).
/// 2. Fallback cho tin nhắn đồng bộ cũ không có JSON `mentions`: nếu văn bản có `@`,
///    dò theo danh sách thành viên nhóm (ưu tiên tên dài hơn trước) và `@All`.
pub fn split_mentions(
    text: &str,
    mentions: &[api::MentionSpan],
    members: &[api::GroupMember],
) -> Vec<MentionSegment> {
    if text.is_empty() {
        return Vec::new();
    }

    if !mentions.is_empty() {
        let mut boundaries: Vec<(usize, usize)> = Vec::with_capacity(text.chars().count() + 1);
        let mut u16_pos = 0usize;
        for (byte_idx, ch) in text.char_indices() {
            boundaries.push((u16_pos, byte_idx));
            u16_pos += ch.len_utf16();
        }
        boundaries.push((u16_pos, text.len()));

        let mut resolved: Vec<(usize, usize, String)> = Vec::with_capacity(mentions.len());
        for sp in mentions {
            if sp.len == 0 {
                continue;
            }
            let Some(start_b) = utf16_to_byte_start(&boundaries, sp.pos) else {
                continue;
            };
            let end_u16 = sp.pos.saturating_add(sp.len);
            let end_b = utf16_to_byte_end(&boundaries, end_u16);
            if start_b < end_b && end_b <= text.len() {
                resolved.push((start_b, end_b, sp.uid.clone()));
            }
        }
        resolved.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));

        if !resolved.is_empty() {
            let mut out = Vec::new();
            let mut cursor = 0usize;
            for (start_b, end_b, uid) in resolved {
                if start_b < cursor {
                    continue;
                }
                if start_b > cursor {
                    out.push(MentionSegment::Text(text[cursor..start_b].to_string()));
                }
                let slice = &text[start_b..end_b];
                let is_all = uid == "-1" || slice.eq_ignore_ascii_case("@all");
                out.push(MentionSegment::Mention {
                    text: slice.to_string(),
                    uid,
                    is_all,
                });
                cursor = end_b;
            }
            if cursor < text.len() {
                out.push(MentionSegment::Text(text[cursor..].to_string()));
            }
            return out;
        }
    }

    if !text.contains('@') {
        return vec![MentionSegment::Text(text.to_string())];
    }

    // Fallback cho tin đồng bộ cũ thiếu `mentions`: sắp xếp thành viên theo tên dài nhất trước.
    let mut sorted_members: Vec<(&str, &str)> = members
        .iter()
        .filter_map(|m| {
            let name = m.name.trim();
            (!name.is_empty() && !m.uid.trim().is_empty()).then_some((name, m.uid.trim()))
        })
        .collect();
    sorted_members.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

    let mut out = Vec::new();
    let mut plain_start = 0usize;
    let mut scan = 0usize;
    while let Some(rel) = text[scan..].find('@') {
        let at = scan + rel;
        if !is_mention_boundary_before(text, at) {
            scan = at + 1;
            continue;
        }
        let after_at = at + 1;
        let rest = &text[after_at..];

        // Ưu tiên khớp dài nhất giữa tên thành viên và `@All`.
        let mut matched: Option<(usize, String, bool)> = None;
        for &(name, uid) in &sorted_members {
            if rest.starts_with(name) {
                let end_b = after_at + name.len();
                if is_mention_boundary_after(text, end_b) {
                    matched = Some((end_b, uid.to_string(), false));
                    break;
                }
            }
        }
        if rest.len() >= 3 && rest.is_char_boundary(3) && rest[..3].eq_ignore_ascii_case("all") {
            let end_b = after_at + 3;
            let all_better = matched.as_ref().map_or(true, |(m_end, _, _)| end_b > *m_end);
            if all_better && is_mention_boundary_after(text, end_b) {
                matched = Some((end_b, "-1".to_string(), true));
            }
        }

        if let Some((end_b, uid, is_all)) = matched {
            if at > plain_start {
                out.push(MentionSegment::Text(text[plain_start..at].to_string()));
            }
            out.push(MentionSegment::Mention {
                text: text[at..end_b].to_string(),
                uid,
                is_all,
            });
            plain_start = end_b;
            scan = end_b;
        } else {
            scan = after_at;
        }
    }
    if plain_start < text.len() {
        out.push(MentionSegment::Text(text[plain_start..].to_string()));
    }
    if out.is_empty() {
        out.push(MentionSegment::Text(text.to_string()));
    }
    out
}

/// Render text có mã emoji Zalo bằng sprite (`emoji-map.json`).
#[component]
pub fn EmojiText(text: String, #[props(default = 18)] size: u32) -> Element {
    let parts = api::tokenize_emoji(&text);
    rsx! {
        for (i, part) in parts.into_iter().enumerate() {
            {
                match part {
                    api::EmojiPart::Text(s) => rsx! { span { key: "{i}", "{s}" } },
                    api::EmojiPart::Emoji { pos } => {
                        if let Some(cell_src) = api::emoji_cell_url(&pos) {
                            rsx! {
                                img {
                                    key: "{i}",
                                    class: "emoji-cell-img",
                                    src: "{cell_src}",
                                    style: "width:calc({size}px * var(--emoji-scale, 1));height:calc({size}px * var(--emoji-scale, 1))",
                                    alt: "",
                                    decoding: "async",
                                    draggable: "false",
                                }
                            }
                        } else {
                            rsx! {
                                span {
                                    key: "{i}",
                                    class: "emoji-img",
                                    style: "width:calc({size}px * var(--emoji-scale, 1));height:calc({size}px * var(--emoji-scale, 1));background-position:{pos}",
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Glyph cảm xúc: Ưu tiên SPRITE Zalo (không phải glyph hệ thống):
/// 1. registry reaction (6 mã nhanh — hằng số fallback + vị trí từ map nạp);
/// 2. map emoji Zalo runtime (`emoji-map.json`, mọi mã như "/-hihi");
/// 3. fallback unicode qua `EmojiText` khi chưa nạp được sprite.
#[component]
pub fn ReactGlyph(code: String, #[props(default = 16)] size: u32) -> Element {
    let pos = crate::ui::reaction::reaction_sprite_pos(&code).or_else(|| api::emoji_pos(&code));
    if let Some(pos) = pos {
        if let Some(cell_src) = api::emoji_cell_url(&pos) {
            return rsx! {
                img {
                    key: "{code}-{size}",
                    class: "emoji-cell-img",
                    src: "{cell_src}",
                    style: "width:{size}px;height:{size}px",
                    alt: "",
                    decoding: "async",
                    draggable: "false",
                    aria_hidden: "true",
                }
            };
        }
        return rsx! {
            span {
                key: "{code}-{size}",
                class: "emoji-img",
                style: "width:{size}px;height:{size}px;background-position:{pos}",
                aria_hidden: "true",
            }
        };
    }
    let text = api::reaction_emoji(&code).to_string();
    rsx! {
        EmojiText { text, size }
    }
}

// ---------------------------------------------------------------------------
// Skeleton / empty state hợp nhất (Rail & Sidebar & ChatPane dùng chung)
// ---------------------------------------------------------------------------

/// Dải skeleton khi đang tải danh sách.
#[component]
pub fn SkeletonRows(rows: usize, #[props(default = "thread".to_string())] variant: String) -> Element {
    rsx! {
        div { class: "skel-rows", role: "status", "aria-label": crate::i18n::tr("Đang tải", "Loading"),
            for i in 0..rows {
                div { key: "{i}", class: if variant == "msg" && i % 2 == 1 { "skel-row me" } else { "skel-row" },
                    span { class: "skel sk-av" }
                    div { class: "skel-col",
                        if variant == "thread" {
                            span { class: "skel sk-line w60" }
                            span { class: "skel sk-line w40" }
                        } else {
                            span { class: "skel sk-bubble" }
                        }
                    }
                }
            }
        }
    }
}

/// Trạng thái rỗng hợp nhất: icon SVG + nhãn, không glyph unicode.
#[component]
pub fn EmptyState(text: String, #[props(default = "message".to_string())] icon: String) -> Element {
    rsx! {
        div { class: "empty-state",
            span { class: "empty-ico", Icon { name: icon, size: 26 } }
            p { "{text}" }
        }
    }
}

/// Lớp tra cứu tên & avatar dùng chung cho toàn bộ modal chi tiết (Cảm xúc, Bình chọn, Đã xem):
/// gom mọi nguồn sẵn có theo thứ tự ưu tiên: bản thân (`me`) → batch vừa fetch (`extra`) →
/// RAM cache (`api::cached_user_mini`) → `group_info.members` (khớp cả `uid` lẫn `global`) →
/// `threads` → `friends` → tên gợi ý hợp lệ (`hint_name`).
pub fn resolve_person_identity(
    ui: crate::Ui,
    uid: &str,
    hint_name: &str,
    extra: &std::collections::HashMap<String, api::UserMini>,
) -> (String, String) {
    let key = uid.trim();
    let mut name = String::new();
    let mut avatar = String::new();

    let take_name = |dst: &mut String, cand: &str| {
        if dst.is_empty() && !api::looks_unresolved_uid_name(cand, key) {
            *dst = cand.trim().to_string();
        }
    };
    let take_av = |dst: &mut String, cand: &str| {
        let a = cand.trim();
        if dst.is_empty() && !a.is_empty() && !a.ends_with("/default") {
            *dst = a.to_string();
        }
    };

    if !key.is_empty() && key == ui.my_uid.peek().as_str() {
        let me = ui.me.peek();
        take_name(&mut name, &me.name);
        take_av(&mut avatar, &me.avatar);
    }
    if let Some(ex) = extra.get(key) {
        take_name(&mut name, &ex.name);
        take_av(&mut avatar, &ex.avatar);
    }
    if name.is_empty() || avatar.is_empty() {
        if let Some(c) = api::cached_user_mini(key) {
            take_name(&mut name, &c.name);
            take_av(&mut avatar, &c.avatar);
        }
    }
    if name.is_empty() || avatar.is_empty() {
        let gi = ui.group_info.peek();
        if let Some(gm) = gi.members.iter().find(|m| m.uid == key || m.global == key) {
            take_name(&mut name, &gm.name);
            take_av(&mut avatar, &gm.avatar);
        }
    }
    if name.is_empty() || avatar.is_empty() {
        let th = ui.threads.peek();
        if let Some(t) = th.iter().find(|t| t.id == key && !t.group) {
            take_name(&mut name, &t.name);
            take_av(&mut avatar, &t.avatar);
        }
    }
    if name.is_empty() || avatar.is_empty() {
        let fr = ui.friends.peek();
        if let Some(f) = fr.iter().find(|f| f.uid == key) {
            take_name(&mut name, &f.name);
            take_av(&mut avatar, &f.avatar);
        }
    }
    if name.is_empty() {
        take_name(&mut name, hint_name);
    }
    if name.is_empty() {
        let fallback = hint_name.trim();
        name = if !fallback.is_empty() {
            fallback.to_string()
        } else if key.len() > 8 {
            format!("{}…", &key[..6])
        } else {
            key.to_string()
        };
    }
    (name, avatar)
}

/// Kiểm tra xem hồ sơ `uid` có còn thiếu tên thật hoặc thiếu avatar (cần gọi batch API) không.
pub fn person_needs_profile_fetch(uid: &str, name: &str, avatar: &str) -> bool {
    let key = uid.trim();
    if key.is_empty() || key == "0" {
        return false;
    }
    api::looks_unresolved_uid_name(name, key) || avatar.trim().is_empty()
}

/// Kiểm tra drag event có mang file từ hệ điều hành (không phải kéo text/sticker nội bộ).
pub fn is_os_file_drag(e: &DragEvent) -> bool {
    use dioxus::html::HasFileData;
    let dt = e.data_transfer();
    !e.files().is_empty()
        || !dt.files().is_empty()
        || dt
            .get_data("text/uri-list")
            .is_some_and(|s| s.contains("file://"))
}

/// Trích xuất danh sách đường dẫn tệp thật từ OS drag-and-drop (`dioxus-desktop` `HasFileData`).
pub fn extract_dropped_file_paths(e: &DragEvent) -> Vec<String> {
    use dioxus::html::HasFileData;
    let mut paths: Vec<String> = Vec::new();
    for f in e.files().into_iter().chain(e.data_transfer().files()) {
        let p = f.path();
        if p.is_file() {
            let s = p.to_string_lossy().into_owned();
            if !s.is_empty() && !paths.contains(&s) {
                paths.push(s);
            }
        }
    }
    if paths.is_empty() {
        if let Some(raw) = e.data_transfer().get_data("text/uri-list") {
            for line in raw.lines() {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') {
                    continue;
                }
                if let Some(rest) = l.strip_prefix("file://") {
                    let decoded = rest.replace("%20", " ");
                    let pb = std::path::PathBuf::from(&decoded);
                    if pb.is_file() && !paths.contains(&decoded) {
                        paths.push(decoded);
                    }
                }
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::{
        avatar_fallback_text, group_stack_count_label, initial_of, split_mentions, MentionSegment,
    };
    use crate::api::{GroupMember, MentionSpan};

    #[test]
    fn initial_theo_ten_cuoi_cung_nhu_zalo() {
        // Zalo lấy ký tự đầu của TÊN (từ cuối), không phải của họ.
        assert_eq!(initial_of("Nguyễn Văn An"), "A");
        assert_eq!(initial_of("  Trần   Bình  "), "B");
        assert_eq!(initial_of("An"), "A");
        assert_eq!(initial_of(""), "?");
        assert_eq!(initial_of("   "), "?");
        assert_eq!(initial_of("an"), "A");
        assert_eq!(initial_of("Người dùng …7480"), "7");
        assert_eq!(super::thread_time(0), "");
        assert_eq!(super::thread_time(-1), "");
    }

    #[test]
    fn fallback_avatar_oa_glyph_rieng_con_lai_chu_cai() {
        // OA thiếu ảnh → glyph "OA", không lấy chữ cái tên OA.
        assert_eq!(avatar_fallback_text("Zalo OA", true), "OA");
        assert_eq!(avatar_fallback_text("", true), "OA");
        // Nhóm/người vẫn chữ cái đầu tên như Zalo.
        assert_eq!(avatar_fallback_text("Nguyễn Văn An", false), "A");
        assert_eq!(avatar_fallback_text("Nhóm ABC", false), "A");
        assert_eq!(avatar_fallback_text("", false), "?");
    }

    #[test]
    fn group_stack_count_label_formats_cleanly() {
        assert_eq!(group_stack_count_label(4, 4), "4");
        assert_eq!(group_stack_count_label(18, 3), "18");
        assert_eq!(group_stack_count_label(99, 4), "99");
        assert_eq!(group_stack_count_label(100, 4), "99+");
        assert_eq!(group_stack_count_label(250, 3), "99+");
        assert_eq!(group_stack_count_label(0, 4), "4");
        assert_eq!(group_stack_count_label(-1, 5), "5");
    }

    #[test]
    fn split_mentions_utf16_vietnamese_emoji_bounds_and_all() {
        // 1. Vietnamese multi-byte UTF-8 with explicit UTF-16 offset
        let segs = split_mentions(
            "Chào @Nguyễn Văn A nhé",
            &[MentionSpan { uid: "u1".into(), pos: 5, len: 13 }],
            &[],
        );
        assert_eq!(
            segs,
            vec![
                MentionSegment::Text("Chào ".into()),
                MentionSegment::Mention {
                    text: "@Nguyễn Văn A".into(),
                    uid: "u1".into(),
                    is_all: false,
                },
                MentionSegment::Text(" nhé".into()),
            ]
        );

        // 2. Emoji surrogate pairs (2 UTF-16 units each) before @mention + @All
        // "🎉🔥 " = 2 + 2 + 1 = 5 UTF-16 units; "@Trần Minh" = 10 units; " & " = 3 units; "@All" = 4 units (pos 18)
        let segs = split_mentions(
            "🎉🔥 @Trần Minh & @All",
            &[
                MentionSpan { uid: "u2".into(), pos: 5, len: 10 },
                MentionSpan { uid: "-1".into(), pos: 18, len: 4 },
            ],
            &[],
        );
        assert_eq!(
            segs,
            vec![
                MentionSegment::Text("🎉🔥 ".into()),
                MentionSegment::Mention {
                    text: "@Trần Minh".into(),
                    uid: "u2".into(),
                    is_all: false,
                },
                MentionSegment::Text(" & ".into()),
                MentionSegment::Mention {
                    text: "@All".into(),
                    uid: "-1".into(),
                    is_all: true,
                },
            ]
        );

        // 3. Out-of-bounds and mid-surrogate offsets clamp safely without panic
        let segs = split_mentions(
            "Xin @An",
            &[
                MentionSpan { uid: "u3".into(), pos: 4, len: 999 },
                MentionSpan { uid: "u4".into(), pos: 500, len: 10 },
            ],
            &[],
        );
        assert_eq!(
            segs,
            vec![
                MentionSegment::Text("Xin ".into()),
                MentionSegment::Mention {
                    text: "@An".into(),
                    uid: "u3".into(),
                    is_all: false,
                },
            ]
        );

        // Mid-surrogate offset snaps cleanly to valid UTF-8 char boundaries
        let segs = split_mentions(
            "🎉@An",
            &[MentionSpan { uid: "u5".into(), pos: 1, len: 3 }],
            &[],
        );
        assert_eq!(segs.len(), 2);

        // 4. Fallback scan for older synced messages without mentions JSON:
        //    longest member name first + @All + ignore email addresses
        let members = vec![
            GroupMember { uid: "u_short".into(), name: "Nguyễn Văn An".into(), ..Default::default() },
            GroupMember { uid: "u_long".into(), name: "Nguyễn Văn Anh".into(), ..Default::default() },
        ];
        let segs = split_mentions(
            "Gọi @All và @Nguyễn Văn Anh, mail user@all.com nhé",
            &[],
            &members,
        );
        assert_eq!(
            segs,
            vec![
                MentionSegment::Text("Gọi ".into()),
                MentionSegment::Mention {
                    text: "@All".into(),
                    uid: "-1".into(),
                    is_all: true,
                },
                MentionSegment::Text(" và ".into()),
                MentionSegment::Mention {
                    text: "@Nguyễn Văn Anh".into(),
                    uid: "u_long".into(),
                    is_all: false,
                },
                MentionSegment::Text(", mail user@all.com nhé".into()),
            ]
        );
    }
}
