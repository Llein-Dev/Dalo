//! Danh sách hội thoại. Nội dung đổi theo tab rail (Tin nhắn / Cloud /
//! Thùng rác / Bạn bè / Thông báo / Tiện ích). View Tin nhắn có tabs
//! `Ưu tiên`/`Khác` + toolbar phân loại như Zalo PC.

use std::collections::HashMap;

use dioxus::prelude::*;

use crate::api;
use crate::i18n::{t, Lang};
use crate::ui::common::{
    thread_time, Avatar, EmojiText, GroupAvatar, Icon, Logo, ReactGlyph, SkeletonRows,
};
use crate::Ui;

/// Loại dòng xem trước khi tin cuối không phải text: (icon, nhãn).
pub fn preview_parts(last: &str) -> Option<(&'static str, &'static str)> {
    match last.trim() {
        "[Sticker]" => Some(("sticker", "Sticker")),
        "[Ảnh]" | "[Hình ảnh]" => Some(("image", "Ảnh")),
        "[GIF]" => Some(("image", "GIF")),
        "[Video]" => Some(("video", "Video")),
        "[Tệp]" => Some(("file", "Tệp")),
        "[Tin nhắn thoại]" => Some(("mic", "Tin nhắn thoại")),
        "[Vị trí]" => Some(("pin-map", "Vị trí")),
        "[Danh thiếp]" => Some(("users", "Danh thiếp")),
        "[Cuộc gọi]" => Some(("phone", "Cuộc gọi")),
        "[Liên kết]" => Some(("link", "Liên kết")),
        "[Tin nhắn]" => Some(("message", "Tin nhắn")),
        _ => None,
    }
}

fn localize_preview(last: &str, lang: Lang) -> Option<&'static str> {
    if !lang.is_en() {
        return None;
    }
    match last.trim() {
        "[Sticker]" => Some("[Sticker]"),
        "[Ảnh]" | "[Hình ảnh]" => Some("[Photo]"),
        "[GIF]" => Some("[GIF]"),
        "[Video]" => Some("[Video]"),
        "[Tệp]" => Some("[File]"),
        "[Tin nhắn thoại]" => Some("[Voice message]"),
        "[Vị trí]" => Some("[Location]"),
        "[Danh thiếp]" => Some("[Contact card]"),
        "[Cuộc gọi]" => Some("[Call]"),
        "[Liên kết]" => Some("[Link]"),
        "[Tin nhắn]" => Some("[Message]"),
        _ => None,
    }
}

/// Phân loại tab chuẩn Zalo PC: Khác = chỉ các hội thoại đã chuyển sang mục Khác (`archivedchat`).
/// Tắt thông báo (`muted`) vẫn nằm ở tab Ưu tiên (có icon chuông tắt), không bị đẩy sang Khác.
pub fn is_other_thread(t: &api::Thread) -> bool {
    t.archived
}

/// Hội thoại có hoạt động thực sự để hiển thị trên danh sách Tin nhắn sidebar
/// (không đổ hàng trăm bạn bè / nhóm chưa từng nhắn tin hay dòng ma `last == ""`
/// dù có `last_ts > 0` lên sidebar; những người chưa từng nhắn vẫn tìm được tức thì
/// qua ô Tìm kiếm và tab Danh bạ).
pub fn is_active_conversation(t: &api::Thread, active_id: Option<&str>) -> bool {
    t.pinned
        || t.unread > 0
        || t.cloud
        || !t.last.trim().is_empty()
        || active_id.is_some_and(|aid| aid == t.id)
}

/// Hội thoại 1-1 từ người chưa có trong danh bạ (gom vào mục "Tin nhắn từ người lạ").
pub fn is_stranger_thread(t: &api::Thread) -> bool {
    !t.is_friend && !t.group && !t.oa && !t.cloud && !t.pinned && !t.archived && !t.hidden
}

/// Mục hiển thị trên danh sách hội thoại sidebar (hội thoại lẻ hoặc nhóm Tin nhắn từ người lạ).
#[derive(Clone, PartialEq, Debug)]
pub enum SidebarEntry {
    Thread(api::Thread),
    StrangersGroup {
        count: usize,
        unread: i64,
        last_ts: i64,
    },
}

/// Dựng danh sách mục hiển thị cho tab `Ưu tiên`, `Khác` hoặc bộ lọc `Người lạ`.
pub fn build_sidebar_entries(
    visible_pool: &[api::Thread],
    tab_other: bool,
    stranger_mode: bool,
    only_unread: bool,
    active_label: Option<i64>,
) -> Vec<SidebarEntry> {
    let matches_filters = |t: &api::Thread| -> bool {
        (!only_unread || t.unread > 0)
            && active_label
                .map(|lid| t.label_ids.contains(&lid))
                .unwrap_or(true)
    };

    if stranger_mode {
        let mut s_rows: Vec<api::Thread> = visible_pool
            .iter()
            .filter(|t| is_stranger_thread(t) && matches_filters(t))
            .cloned()
            .collect();
        s_rows.sort_by(|a, b| b.last_ts.cmp(&a.last_ts));
        return s_rows.into_iter().map(SidebarEntry::Thread).collect();
    }

    if tab_other {
        return visible_pool
            .iter()
            .filter(|t| is_other_thread(t) && matches_filters(t))
            .cloned()
            .map(SidebarEntry::Thread)
            .collect();
    }

    if only_unread || active_label.is_some() {
        return visible_pool
            .iter()
            .filter(|t| !is_other_thread(t) && matches_filters(t))
            .cloned()
            .map(SidebarEntry::Thread)
            .collect();
    }

    let mut stranger_rows: Vec<&api::Thread> = Vec::new();
    let mut entries: Vec<SidebarEntry> = Vec::new();
    for t in visible_pool.iter().filter(|t| !is_other_thread(t)) {
        if is_stranger_thread(t) {
            stranger_rows.push(t);
        } else {
            entries.push(SidebarEntry::Thread(t.clone()));
        }
    }

    if !stranger_rows.is_empty() {
        let count = stranger_rows.len();
        let stranger_last_ts = stranger_rows
            .iter()
            .map(|t| t.last_ts)
            .max()
            .unwrap_or(0);
        let stranger_unread: i64 = stranger_rows
            .iter()
            .filter(|t| !t.muted)
            .map(|t| t.unread.max(0))
            .sum();
        let insert_idx = entries
            .iter()
            .position(|e| match e {
                SidebarEntry::Thread(t) => !t.pinned && t.last_ts < stranger_last_ts,
                SidebarEntry::StrangersGroup { .. } => false,
            })
            .unwrap_or(entries.len());
        entries.insert(
            insert_idx,
            SidebarEntry::StrangersGroup {
                count,
                unread: stranger_unread,
                last_ts: stranger_last_ts,
            },
        );
    }

    entries
}

fn resolve_label_colors(label_ids: &[i64], map: &HashMap<i64, String>) -> Vec<String> {
    label_ids
        .iter()
        .filter_map(|lid| map.get(lid).cloned())
        .take(3)
        .collect()
}

fn short_sender_name(full: &str) -> String {
    let trimmed = full.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .split_whitespace()
        .last()
        .unwrap_or(trimmed)
        .to_string()
}

#[component]
pub fn Sidebar(ui: Ui) -> Element {
    let lang = ui.lang();
    let rail = *ui.rail_tab.read();
    let sync_prog = ui.sync_progress.read().clone();
    let sync_strip_lbl = if sync_prog.messages > 0 {
        if lang.is_en() {
            format!("Syncing · {} msgs ({}%)", sync_prog.messages, sync_prog.percent)
        } else {
            format!("Đang đồng bộ · {} tin ({}%)", sync_prog.messages, sync_prog.percent)
        }
    } else {
        sync_prog.status.clone()
    };
    rsx! {
        aside { class: "sidebar",
            match rail {
                0 => rsx! { ThreadsView { ui } },
                1 => rsx! { crate::ui::contacts::ContactsSidebar { ui } },
                2 => rsx! { NotificationsView { ui } },
                4 => rsx! { TrashView { ui } },
                _ => rsx! { ThreadsView { ui } },
            }
            if sync_prog.running {
                button {
                    class: "side-sync-strip",
                    r#type: "button",
                    title: t(lang, "Xem tiến trình đồng bộ tin nhắn", "View message sync progress"),
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.sync_open.set(true);
                    },
                    div { class: "side-sync-top",
                        span { class: "side-sync-lbl", "{sync_strip_lbl}" }
                    }
                    div { class: "sync-bar-track mini",
                        div { class: "sync-bar-fill active", style: "width:{sync_prog.percent}%" }
                    }
                }
            }
        }
    }
}

#[component]
fn ThreadsView(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut visible_limit = use_signal(|| 35usize);
    let mut filter_key = use_signal(|| (false, false, false, None::<i64>));
    use_effect(move || {
        let key = (
            *ui.side_tab.read() == 1,
            *ui.stranger_filter.read(),
            *ui.only_unread.read(),
            *ui.label_filter.read(),
        );
        if *filter_key.peek() != key {
            filter_key.set(key);
            visible_limit.set(35);
            let _ = document::eval(
                "const el=document.getElementById('thread-list-scroll');if(el)el.scrollTop=0;",
            );
        }
    });

    let q = ui.search.read().trim().to_lowercase();
    let search_open = *ui.search_open.read();
    let search_scope = *ui.search_scope.read();
    let only_unread = *ui.only_unread.read();
    let active_label = *ui.label_filter.read();
    let stranger_mode = *ui.stranger_filter.read();
    let labels = ui.conv_labels.read().clone();
    let label_color_map: HashMap<i64, String> = labels
        .iter()
        .map(|lb| (lb.id, lb.color.clone()))
        .collect();
    let filter_open = *ui.side_filter_open.read();
    let tab_other = *ui.side_tab.read() == 1;
    let all = ui.threads.read().clone();
    let active_id = ui.active.read().clone();
    // Chuẩn Zalo gốc: hội thoại đã ẩn không bao giờ xuất hiện trong danh sách
    // sidebar (chỉ tìm lại qua ô Tìm kiếm kèm mật mã), và chỉ hiện các hội thoại
    // có tin nhắn cuối / ghim / chưa đọc / Cloud (không đổ toàn bộ danh bạ bạn bè).
    let visible_pool: Vec<api::Thread> = all
        .iter()
        .filter(|t| !t.hidden && is_active_conversation(t, active_id.as_deref()))
        .cloned()
        .collect();
    // Hội thoại ẩn CÓ TIN MỚI → icon search đổi màu nhẹ (chỉ báo "có điều đang
    // chờ sau mã ẩn"); ẩn không có tin mới thì không báo gì cả.
    let hidden_unread = all
        .iter()
        .filter(|t| t.hidden && t.unread > 0)
        .count();
    let entries = build_sidebar_entries(
        &visible_pool,
        tab_other,
        stranger_mode,
        only_unread,
        active_label,
    );
    let cur_filter_key = (tab_other, stranger_mode, only_unread, active_label);
    let effective_limit = if *filter_key.peek() != cur_filter_key {
        35
    } else {
        *visible_limit.read()
    };
    let total_entries = entries.len();
    let limit = effective_limit.min(total_entries);
    let remaining = total_entries.saturating_sub(limit);
    let more_btn_lbl = if lang.is_en() {
        format!("Load more ({remaining})")
    } else {
        format!("Tải thêm ({remaining})")
    };
    let loading = *ui.loading_threads.read();
    let total = visible_pool.len();
    let unread_prior: i64 = visible_pool
        .iter()
        .filter(|t| !t.muted && !is_other_thread(t))
        .map(|t| t.unread.max(0))
        .sum();
    let unread_other: i64 = visible_pool
        .iter()
        .filter(|t| !t.muted && is_other_thread(t))
        .map(|t| t.unread.max(0))
        .sum();

    rsx! {
        div { class: "side-head",
            div { class: "search-row",
                div { class: if search_open { "search-wrap focused" } else { "search-wrap" },
                    span {
                        class: if hidden_unread > 0 {
                            "search-icon has-hidden-unread"
                        } else {
                            "search-icon"
                        },
                        title: if hidden_unread > 0 {
                            t(lang, "Có hội thoại ẩn với tin nhắn mới — gõ tên và nhập mã để xem", "Hidden chat has new messages — enter its PIN to view")
                        } else {
                            ""
                        },
                        Icon { name: "search".to_string(), size: 14 }
                    }
                    input {
                        id: "thread-search",
                        class: "search",
                        placeholder: t(lang, "Tìm kiếm", "Search"),
                        value: "{ui.search}",
                        onfocus: move |_| {
                            let mut ui = ui;
                            ui.search_open.set(true);
                            if ui.friends.read().is_empty() {
                                crate::load_contacts_now(ui);
                            }
                        },
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.search_open.set(true);
                        },
                        oninput: move |e| {
                            let mut ui = ui;
                            ui.search.set(e.value());
                            if !*ui.search_open.read() {
                                ui.search_open.set(true);
                            }
                        },
                    }
                    if !q.is_empty() {
                        button {
                            class: "search-clear",
                            r#type: "button",
                            title: t(lang, "Xoá từ khoá", "Clear search"),
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.search.set(String::new());
                            },
                            Icon { name: "close".to_string(), size: 12 }
                        }
                    }
                }
                if search_open {
                    button {
                        class: "search-close-btn",
                        r#type: "button",
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.search_open.set(false);
                            ui.search.set(String::new());
                            ui.search_scope.set(0);
                            ui.search_msg_filter.set(None);
                        },
                        {t(lang, "Đóng", "Close")}
                    }
                } else {
                    button {
                        class: "icon-btn side-act-btn",
                        title: t(lang, "Thêm bạn / Tạo chat mới", "Add friend / New chat"),
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.rail_tab.set(1);
                            ui.contacts_tab.set(3);
                        },
                        Icon { name: "user-plus".to_string(), size: 16 }
                    }
                    button {
                        class: "icon-btn side-act-btn",
                        title: t(lang, "Tạo nhóm chat", "Create group chat"),
                        onclick: move |_| {
                            let mut ui = ui;
                            if ui.friends.read().is_empty() {
                                crate::load_contacts_now(ui);
                            }
                            ui.create_group_open.set(true);
                        },
                        Icon { name: "add-member".to_string(), size: 16 }
                    }
                }
            }
            if search_open && !q.is_empty() {
                div { class: "side-tabs search-tabs",
                    for (sc_idx, sc_lbl) in [
                        (0usize, t(lang, "Tất cả", "All")),
                        (1, t(lang, "Liên hệ", "Contacts")),
                        (2, t(lang, "Nhóm", "Groups")),
                        (3, t(lang, "Tin nhắn", "Messages")),
                    ] {
                        button {
                            key: "sc-{sc_idx}",
                            class: if search_scope == sc_idx { "side-tab on" } else { "side-tab" },
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.search_scope.set(sc_idx);
                            },
                            "{sc_lbl}"
                        }
                    }
                }
            } else if !search_open {
                div { class: "side-tabs",
                    button {
                        class: if !tab_other && !stranger_mode { "side-tab on" } else { "side-tab" },
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.side_tab.set(0);
                            ui.stranger_filter.set(false);
                        },
                        {t(lang, "Ưu tiên", "Focused")}
                        if unread_prior > 0 {
                            span { class: "side-tab-count unread",
                                if unread_prior > 99 { "99+" } else { "{unread_prior}" }
                            }
                        }
                    }
                    button {
                        class: if tab_other && !stranger_mode { "side-tab on" } else { "side-tab" },
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.side_tab.set(1);
                            ui.stranger_filter.set(false);
                        },
                        {t(lang, "Khác", "Other")}
                        if unread_other > 0 {
                            span { class: "side-tab-count unread",
                                if unread_other > 99 { "99+" } else { "{unread_other}" }
                            }
                        }
                    }
                    if stranger_mode {
                        button {
                            class: "stranger-pill",
                            r#type: "button",
                            title: t(lang, "Quay lại Ưu tiên", "Back to Focused"),
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.stranger_filter.set(false);
                            },
                            {t(lang, "Người lạ", "Strangers")}
                            span { class: "stranger-pill-x", "×" }
                        }
                    }
                    span { class: "side-tab-right",
                        button {
                            class: if filter_open || only_unread || active_label.is_some() { "side-tab on" } else { "side-tab" },
                            title: t(lang, "Phân loại hội thoại", "Filter conversations"),
                            onclick: move |_| {
                                let mut ui = ui;
                                let cur = *ui.side_filter_open.read();
                                ui.side_filter_open.set(!cur);
                            },
                            Icon { name: "sort".to_string(), size: 14 }
                        }
                    }
                }
                if filter_open {
                    div { class: "filters",
                        button {
                            class: if !only_unread && active_label.is_none() { "chip on" } else { "chip" },
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.only_unread.set(false);
                                ui.label_filter.set(None);
                            },
                            {t(lang, "Tất cả", "All")}
                        }
                        button {
                            class: if only_unread { "chip on" } else { "chip" },
                            onclick: move |_| {
                                let mut ui = ui;
                                let cur = *ui.only_unread.read();
                                ui.only_unread.set(!cur);
                            },
                            {t(lang, "Chưa đọc", "Unread")}
                        }
                        for lb in labels.iter() {
                            button {
                                key: "flb-{lb.id}",
                                class: if active_label == Some(lb.id) { "chip on" } else { "chip" },
                                onclick: {
                                    let lid = lb.id;
                                    move |_| {
                                        let mut ui = ui;
                                        let next = if *ui.label_filter.read() == Some(lid) { None } else { Some(lid) };
                                        ui.label_filter.set(next);
                                    }
                                },
                                span { class: "chip-dot", style: "background:{lb.color}" }
                                "{lb.text}"
                            }
                        }
                        if loading {
                            span { class: "spin-dot ml-auto" }
                        }
                    }
                }
            }
        }
        if search_open {
            // key theo q: đổi từ khoá → remount → trạng thái lazy-load reset về 20.
            SidebarSearchResults { key: "sr-{q}-{search_scope}", ui, q, scope: search_scope, all }
        } else {
            div {
                id: "thread-list-scroll",
                class: "thread-list",
                onmounted: move |_| {
                    let _ = document::eval(
                        "(()=>{const el=document.getElementById('thread-list-scroll');if(!el||el.__zlScroll)return;el.__zlScroll=true;let busy=false;const check=()=>{if(busy)return;if(el.scrollHeight-el.scrollTop-el.clientHeight<180){const b=document.getElementById('thread-list-more');if(b){busy=true;b.click();setTimeout(()=>{busy=false;},80);}}};el.addEventListener('scroll',check,{passive:true});})()",
                    );
                },
                if entries.is_empty() {
                    if loading && total == 0 {
                        SkeletonRows { rows: 6usize, variant: "thread".to_string() }
                    } else {
                        div { class: "empty-note empty-note-col",
                            Logo { size: 46, class: "empty-logo".to_string() }
                            div { class: "empty-note-title",
                                if stranger_mode {
                                    {t(lang, "Không có tin nhắn từ người lạ", "No stranger messages")}
                                } else if total == 0 {
                                    {t(lang, "Chưa có hội thoại", "No conversations yet")}
                                } else if tab_other {
                                    {t(lang, "Không có tin nhắn khác", "No other messages")}
                                } else {
                                    {t(lang, "Không có hội thoại khớp", "No matching conversations")}
                                }
                            }
                            div { class: "empty-note-sub",
                                if stranger_mode {
                                    {t(lang, "Tin nhắn từ người chưa có trong danh bạ sẽ xuất hiện ở đây.", "Messages from people not in your contacts will appear here.")}
                                } else if tab_other {
                                    {t(lang, "Hội thoại chuyển sang Khác sẽ xuất hiện ở đây.", "Archived conversations will appear here.")}
                                } else if total == 0 {
                                    {t(lang, "Bắt đầu trò chuyện mới hoặc đồng bộ lịch sử từ điện thoại.", "Start a new chat or sync history from your phone.")}
                                } else {
                                    {t(lang, "Thử xoá bộ lọc chưa đọc hoặc thẻ phân loại hiện tại.", "Try clearing the unread or label filter.")}
                                }
                            }
                        }
                    }
                }
                for entry in entries.into_iter().take(limit) {
                    {
                        match entry {
                            SidebarEntry::Thread(t) => {
                                let is_active = active_id.as_deref() == Some(t.id.as_str());
                                let t_labels = resolve_label_colors(&t.label_ids, &label_color_map);
                                rsx! {
                                    ThreadRow {
                                        key: "{t.id}",
                                        ui,
                                        thread: t,
                                        active: is_active,
                                        label_colors: t_labels,
                                    }
                                }
                            }
                            SidebarEntry::StrangersGroup { count: _, unread, last_ts } => {
                                let time = thread_time(last_ts);
                                let unread_label = if unread > 99 {
                                    "99+".to_string()
                                } else if unread > 5 {
                                    "5+".to_string()
                                } else {
                                    unread.to_string()
                                };
                                let row_cls = if unread > 0 {
                                    "thread stranger-row unread"
                                } else {
                                    "thread stranger-row"
                                };
                                let row_key = "strangers-group";
                                rsx! {
                                    button {
                                        key: "{row_key}",
                                        class: "{row_cls}",
                                        r#type: "button",
                                        onclick: move |_| {
                                            let mut ui = ui;
                                            ui.thread_menu.set(None);
                                            ui.stranger_filter.set(true);
                                        },
                                        span { class: "row-avatar",
                                            div { class: "stranger-av-badge",
                                                Icon { name: "user-question".to_string(), size: 22 }
                                            }
                                        }
                                        div { class: "tmeta",
                                            div { class: "trow",
                                                span { class: "tname", {t(lang, "Tin nhắn từ người lạ", "Stranger messages")} }
                                                if !time.is_empty() {
                                                    span { class: "ttime", "{time}" }
                                                }
                                            }
                                            div { class: "trow tsub-row",
                                                span { class: "tlast", {t(lang, "Chưa có trong danh bạ", "Not in contacts")} }
                                                if unread > 0 {
                                                    span { class: "badge", "{unread_label}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if remaining > 0 {
                    button {
                        id: "thread-list-more",
                        class: "thread-load-more",
                        r#type: "button",
                        onclick: move |_| {
                            let next = (*visible_limit.peek() + 30).min(total_entries);
                            visible_limit.set(next);
                        },
                        "{more_btn_lbl}"
                    }
                }
            }
        }
    }
}

/// Chế độ tìm kiếm kiểu Zalo PC (chỉ kích hoạt khi bấm vào ô Tìm kiếm).
#[component]
fn SidebarSearchResults(ui: Ui, q: String, scope: usize, all: Vec<api::Thread>) -> Element {
    // Lazy-load: render từng lô 20, kéo tới đáy tự nạp lô tiếp
    // (IntersectionObserver) — danh sách dài không render một lần.
    let mut shown = use_signal(|| 20usize);
    let lang = ui.lang();
    let friends = ui.friends.read().clone();
    let active_msg_filter = *ui.search_msg_filter.read();
    let recent_ids = ui.recent_searches.read().clone();

    let push_recent = |mut ui: Ui, tid: String| {
        let mut list = ui.recent_searches.read().clone();
        list.retain(|x| x != &tid);
        list.insert(0, tid);
        list.truncate(10);
        ui.recent_searches.set(list);
    };

    if q.is_empty() {
        // Nếu người dùng đã bấm chip Lọc tin nhắn ("Nhắc bạn" / "Biểu cảm") → truy vấn toàn bộ DB.
        if let Some(mode) = active_msg_filter {
            let me = ui.me.read().clone();
            let own_uid = if !me.uid.is_empty() { me.uid } else { ui.my_uid.read().clone() };
            let own_name = me.name;
            let filtered = api::filter_messages_global(mode, &own_uid, &own_name, 50);
            let title_lbl = if mode == "mentions" {
                t(lang, "Tin nhắn nhắc bạn", "Messages mentioning you")
            } else {
                t(lang, "Tin nhắn có biểu cảm", "Messages with reactions")
            };
            return rsx! {
                div { class: "thread-list search-results",
                    div { class: "search-filter-sec top",
                        div { class: "search-sec-title", {t(lang, "Lọc tin nhắn", "Filter messages")} }
                        div { class: "search-filter-chips",
                            button {
                                class: if mode == "mentions" { "search-filter-chip on" } else { "search-filter-chip" },
                                r#type: "button",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    let next = if *ui.search_msg_filter.read() == Some("mentions") { None } else { Some("mentions") };
                                    ui.search_msg_filter.set(next);
                                },
                                {t(lang, "Nhắc bạn", "Mentions")}
                            }
                            button {
                                class: if mode == "reactions" { "search-filter-chip on" } else { "search-filter-chip" },
                                r#type: "button",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    let next = if *ui.search_msg_filter.read() == Some("reactions") { None } else { Some("reactions") };
                                    ui.search_msg_filter.set(next);
                                },
                                {t(lang, "Biểu cảm", "Reactions")}
                            }
                        }
                    }
                    div { class: "search-sec-title", "{title_lbl} ({filtered.len()})" }
                    if filtered.is_empty() {
                        div { class: "empty-note", {t(lang, "Chưa có tin nhắn phù hợp trong bộ nhớ cục bộ", "No matching messages in local cache")} }
                    }
                    for (i, (tid, msg)) in filtered.into_iter().enumerate() {
                        {
                            let tinfo = all.iter().find(|x| x.id == tid);
                            let tname = tinfo.map(|x| x.name.clone()).unwrap_or_else(|| tid.clone());
                            let tavatar = tinfo.map(|x| x.avatar.clone()).unwrap_or_default();
                            let tgroup = tinfo.map(|x| x.group).unwrap_or(false);
                            let toa = tinfo.map(|x| x.oa).unwrap_or(false);
                            let ttime = thread_time(msg.ts);
                            let mid = msg.id.clone();
                            let cid = msg.cli_id.clone();
                            let ts = msg.ts;
                            let react_preview: String = msg
                                .reactions
                                .iter()
                                .take(3)
                                .map(|r| r.emoji.as_str())
                                .collect::<Vec<_>>()
                                .join(" ");
                            let snippet = if msg.text.trim().is_empty() {
                                t(lang, "[Nội dung]", "[Content]").to_string()
                            } else {
                                msg.text.clone()
                            };
                            rsx! {
                                button {
                                    key: "sfm-{i}-{tid}-{ts}",
                                    class: "thread",
                                    onclick: move |_| {
                                        let mut ui = ui;
                                        push_recent(ui, tid.clone());
                                        ui.search_open.set(false);
                                        ui.search.set(String::new());
                                        ui.search_msg_filter.set(None);
                                        crate::select_thread(ui, tid.clone());
                                        let mid2 = mid.clone();
                                        let cid2 = cid.clone();
                                        spawn(async move {
                                            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                                            crate::jump_to(ui, mid2, cid2, ts);
                                        });
                                    },
                                    span { class: "row-avatar",
                                        Avatar { src: tavatar, name: tname.clone(), size: 40, group: tgroup, oa: toa }
                                    }
                                    div { class: "tmeta",
                                        div { class: "trow",
                                            span { class: "tname", "{tname}" }
                                            span { class: "ttime", "{ttime}" }
                                        }
                                        div { class: "trow",
                                            span { class: "tlast",
                                                if !react_preview.is_empty() {
                                                    "{react_preview} · {snippet}"
                                                } else {
                                                    "{snippet}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            };
        }

        // Mặc định khi vừa bấm ô Tìm kiếm (chưa gõ): "Tìm gần đây" (1 dòng gọn + badge sĩ số nhóm)
        // và cụm "Lọc tin nhắn" (Nhắc bạn · Biểu cảm) ngay phía dưới giống Zalo PC.
        let mut recents: Vec<api::Thread> = Vec::new();
        for rid in &recent_ids {
            if let Some(t) = all.iter().find(|x| &x.id == rid && !x.hidden) {
                recents.push(t.clone());
            }
        }
        for t in all.iter().filter(|x| !x.hidden) {
            if recents.len() >= 10 {
                break;
            }
            if !recents.iter().any(|r| r.id == t.id) {
                recents.push(t.clone());
            }
        }
        return rsx! {
            div { class: "thread-list search-results",
                div { class: "search-sec-title", {t(lang, "Tìm gần đây", "Recent")} }
                if recents.is_empty() {
                    div { class: "empty-note", {t(lang, "Nhập tên, SĐT hoặc nội dung tin nhắn để tìm", "Enter a name, phone number, or message text to search")} }
                }
                for t in recents {
                    {
                        let tid = t.id.clone();
                        let mcount = t.member;
                        rsx! {
                            button {
                                key: "sr-{t.id}",
                                class: "search-recent-row",
                                r#type: "button",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    push_recent(ui, tid.clone());
                                    ui.search_open.set(false);
                                    ui.search.set(String::new());
                                    ui.search_msg_filter.set(None);
                                    crate::select_thread(ui, tid.clone());
                                },
                                span { class: "search-recent-av",
                                    Avatar { src: t.avatar.clone(), name: t.name.clone(), size: 36, group: t.group, oa: t.oa }
                                    if t.group && mcount > 0 {
                                        span { class: "search-group-badge", "{mcount}" }
                                    }
                                }
                                span { class: "search-recent-name", "{t.name}" }
                            }
                        }
                    }
                }
                div { class: "search-filter-sec",
                    div { class: "search-sec-title", {t(lang, "Lọc tin nhắn", "Filter messages")} }
                    div { class: "search-filter-chips",
                        button {
                            class: "search-filter-chip",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.search_msg_filter.set(Some("mentions"));
                            },
                            {t(lang, "Nhắc bạn", "Mentions")}
                        }
                        button {
                            class: "search-filter-chip",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.search_msg_filter.set(Some("reactions"));
                            },
                            {t(lang, "Biểu cảm", "Reactions")}
                        }
                    }
                }
            }
        };
    }

    let active_id = ui.active.read().clone();
    let label_color_map: HashMap<i64, String> = ui
        .conv_labels
        .read()
        .iter()
        .map(|lb| (lb.id, lb.color.clone()))
        .collect();
    let unlocked_hidden = ui.unlocked_hidden.read().clone();
    // Quy tắc riêng tư (chuẩn Zalo web): hội thoại ẩn KHÔNG hiện tên, avatar,
    // hay tin nhắn trong search theo TÊN. Cách duy nhất gọi ra: gõ ĐÚNG MÃ
    // 4 số vào ô search → hội thoại ẩn có mã đó hiện lên (nhập mã = mở khoá).
    let is_unlocked = |tid: &str| unlocked_hidden.contains(tid);
    let matched_threads: Vec<api::Thread> = all
        .iter()
        .filter(|t| t.name.to_lowercase().contains(&q) || t.last.to_lowercase().contains(&q))
        .filter(|t| match scope {
            1 => !t.group,
            2 => t.group,
            _ => true,
        })
        // Hội thoại ẩn chỉ hiện khi đang mở khoá (đang xem nó).
        .filter(|t| !t.hidden || is_unlocked(&t.id))
        .cloned()
        .collect();
    // Gõ đúng mã 4 số → gọi ra hội thoại ẩn được mã đó bảo vệ.
    let pin_unlock_matches: Vec<api::Thread> =
        if q.len() == 4 && q.chars().all(|c| c.is_ascii_digit()) {
            all.iter()
                .filter(|t| {
                    t.hidden
                        && t.pin_protected
                        && !is_unlocked(&t.id)
                        && crate::api::verify_thread_pin(&t.id, &q)
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
    let hidden_uids: std::collections::HashSet<String> = all
        .iter()
        .filter(|t| t.hidden && !is_unlocked(&t.id))
        .map(|t| t.id.clone())
        .collect();
    let matched_friends: Vec<api::FriendItem> = if scope == 0 || scope == 1 {
        friends
            .iter()
            .filter(|f| {
                (f.name.to_lowercase().contains(&q)
                    || f.zalo_name.to_lowercase().contains(&q)
                    || f.uid.contains(&q))
                    && !matched_threads.iter().any(|t| t.id == f.uid)
                    // Bạn có hội thoại đã ẩn (chưa mở khoá) cũng không hiện tên.
                    && !hidden_uids.contains(&f.uid)
            })
            .take(10)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let matched_msgs: Vec<(String, api::Message)> = if scope == 0 || scope == 3 {
        api::search_messages_global(&q, 50)
            .into_iter()
            // Không hiện lịch sử tin nhắn của hội thoại đã ẩn (chưa mở khoá).
            .filter(|(tid, _)| is_unlocked(tid) || !hidden_uids.contains(tid))
            .collect()
    } else {
        Vec::new()
    };

    let msg_total = matched_msgs.len();
    let msg_shown = (*shown.read()).min(msg_total);
    let has_more = msg_shown < msg_total;

    let nothing = matched_threads.is_empty()
        && matched_friends.is_empty()
        && matched_msgs.is_empty()
        && pin_unlock_matches.is_empty();
    let nothing_msg = if lang.is_en() {
        format!("No results found for \"{q}\"")
    } else {
        format!("Không tìm thấy kết quả cho \"{q}\"")
    };
    let threads_sec_title = format!("{} ({})", t(lang, "Hội thoại", "Conversations"), matched_threads.len());
    let friends_sec_title = format!("{} ({})", t(lang, "Bạn bè", "Friends"), matched_friends.len());
    let msgs_sec_title = format!("{} ({})", t(lang, "Tin nhắn", "Messages"), matched_msgs.len());
    let hidden_sec_title = format!("{} ({})", t(lang, "Hội thoại ẩn", "Hidden conversations"), pin_unlock_matches.len());
    let more_lbl = if lang.is_en() {
        format!("Showing {msg_shown}/{msg_total} — scroll down to load more")
    } else {
        format!("Hiện {msg_shown}/{msg_total} — cuộn xuống để tải tiếp")
    };
    rsx! {
        div { class: "thread-list search-results",
            if nothing {
                div { class: "empty-note", "{nothing_msg}" }
            }
            if !matched_threads.is_empty() && scope != 3 {
                div { class: "search-sec-title", "{threads_sec_title}" }
                for t in matched_threads {
                    {
                        let is_active = active_id.as_deref() == Some(t.id.as_str());
                        let t_labels = resolve_label_colors(&t.label_ids, &label_color_map);
                        rsx! {
                            ThreadRow {
                                key: "st-{t.id}",
                                ui,
                                thread: t,
                                active: is_active,
                                label_colors: t_labels,
                            }
                        }
                    }
                }
            }
            if !matched_friends.is_empty() {
                div { class: "search-sec-title", "{friends_sec_title}" }
                for f in matched_friends {
                    button {
                        key: "sf-{f.uid}",
                        class: "thread",
                        onclick: {
                            let uid = f.uid.clone();
                            move |_| {
                                let mut ui = ui;
                                ui.search_open.set(false);
                                ui.search.set(String::new());
                                crate::open_direct_chat(ui, uid.clone());
                            }
                        },
                        span { class: "row-avatar",
                            Avatar { src: f.avatar.clone(), name: f.name.clone(), size: 40, group: false, oa: false }
                        }
                        div { class: "tmeta",
                            div { class: "trow", span { class: "tname", "{f.name}" } }
                            div { class: "trow",
                                span { class: "tlast",
                                    if f.status.is_empty() {
                                        {t(lang, "Bạn bè", "Friend")}
                                    } else {
                                        "{f.status}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !matched_msgs.is_empty() {
                div { class: "search-sec-title", "{msgs_sec_title}" }
                for (i, (tid, msg)) in matched_msgs.iter().take(msg_shown).enumerate() {
                    {
                        // Clone sang owned: closure onclick cần 'static.
                        let tid = tid.clone();
                        let tinfo = all.iter().find(|x| x.id == tid);
                        let tname = tinfo.map(|x| x.name.clone()).unwrap_or_else(|| tid.clone());
                        let tavatar = tinfo.map(|x| x.avatar.clone()).unwrap_or_default();
                        let tgroup = tinfo.map(|x| x.group).unwrap_or(false);
                        let toa = tinfo.map(|x| x.oa).unwrap_or(false);
                        let ttime = thread_time(msg.ts);
                        let mid = msg.id.clone();
                        let cid = msg.cli_id.clone();
                        let ts = msg.ts;
                        let snippet = msg.text.clone();
                        rsx! {
                            button {
                                key: "sm-{i}-{tid}-{ts}",
                                class: "thread",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    ui.search_open.set(false);
                                    ui.search.set(String::new());
                                    crate::select_thread(ui, tid.clone());
                                    let mid2 = mid.clone();
                                    let cid2 = cid.clone();
                                    spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                                        crate::jump_to(ui, mid2, cid2, ts);
                                    });
                                },
                                span { class: "row-avatar",
                                    Avatar { src: tavatar, name: tname.clone(), size: 40, group: tgroup, oa: toa }
                                }
                                div { class: "tmeta",
                                    div { class: "trow",
                                        span { class: "tname", "{tname}" }
                                        span { class: "ttime", "{ttime}" }
                                    }
                                    div { class: "trow",
                                        span { class: "tlast", "{snippet}" }
                                    }
                                }
                            }
                        }
                    }
                }
                if has_more {
                    // Probe ẩn: IntersectionObserver thấy sentinel là nạp thêm lô.
                    input {
                        id: "search-more-probe",
                        class: "vp-probe",
                        value: "",
                        tabindex: "-1",
                        aria_hidden: "true",
                        oninput: {
                            let mut shown = shown;
                            move |_| {
                                let next = (*shown.read() + 20).min(msg_total);
                                shown.set(next);
                            }
                        },
                    }
                    div {
                        id: "search-more-sentinel",
                        class: "search-more",
                        onmounted: move |_| {
                            let _ = document::eval(
                                "(()=>{const s=document.getElementById('search-more-sentinel');if(!s||s.__io)return;s.__io=true;const p=document.getElementById('search-more-probe');if(!p)return;const io=new IntersectionObserver(es=>{es.forEach(x=>{if(x.isIntersecting){p.value='more';p.dispatchEvent(new Event('input',{bubbles:true}));}});},{rootMargin:'140px'});io.observe(s);})()",
                            );
                        },
                        "{more_lbl}"
                    }
                }
            }
            // Gõ đúng mã 4 số: hội thoại ẩn được mã đó bảo vệ hiện lên.
            // Bấm → mở khoá (chỉ để xem — rời đi là phải nhập mã lại).
            if !pin_unlock_matches.is_empty() {
                div { class: "search-sec-title", "{hidden_sec_title}" }
                for t_item in pin_unlock_matches {
                    button {
                        key: "st-pin-{t_item.id}",
                        class: "thread",
                        onclick: {
                            let tid = t_item.id.clone();
                            let mut ui = ui;
                            move |_| {
                                // Nhập đúng mã rồi bấm = mở khoá tạm để xem.
                                ui.unlocked_hidden.write().insert(tid.clone());
                                ui.search_open.set(false);
                                ui.search.set(String::new());
                                crate::select_thread(ui, tid.clone());
                            }
                        },
                        span { class: "row-avatar",
                            Avatar { src: t_item.avatar.clone(), name: t_item.name.clone(), size: 40, group: t_item.group, oa: t_item.oa }
                        }
                        div { class: "tmeta",
                            div { class: "trow",
                                span { class: "tname", "{t_item.name}" }
                                span { class: "trash-pill amber", {t(lang, "Đã ẩn", "Hidden")} }
                            }
                            div { class: "trow",
                                span { class: "tlast", {t(lang, "Đang xem — rời hội thoại là phải nhập mã lại", "Unlocked temporarily — PIN required again after leaving")} }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ThreadRow(
    ui: Ui,
    thread: api::Thread,
    active: bool,
    label_colors: Vec<String>,
) -> Element {
    let lang = ui.lang();
    let tid = thread.id.clone();
    let time = thread_time(thread.last_ts);
    let preview_icon = preview_parts(&thread.last).map(|(ic, _)| ic);
    let preview = if thread.last.is_empty() {
        if thread.group {
            t(lang, "Nhóm", "Group").to_string()
        } else {
            t(lang, "Chưa có tin nhắn", "No messages yet").to_string()
        }
    } else if let Some(loc) = localize_preview(&thread.last, lang) {
        loc.to_string()
    } else {
        thread.last.clone()
    };
    let sender_prefix = if thread.last.is_empty() || thread.oa {
        String::new()
    } else if thread.last_mine {
        t(lang, "Bạn: ", "You: ").to_string()
    } else if thread.group && !thread.last_sender.is_empty() {
        format!("{}: ", short_sender_name(&thread.last_sender))
    } else {
        String::new()
    };
    let avatar_src = thread.avatar.clone();
    let has_group_stack = thread.group
        && avatar_src.is_empty()
        && thread.member_avatars.iter().any(|u| !u.trim().is_empty());
    let tid_row = tid.clone();
    let tid_avatar = tid.clone();
    let tid_ctx = tid.clone();
    let is_online =
        !thread.group && !thread.oa && !thread.cloud && matches!(thread.presence.as_str(), "online" | "1");
    let row_cls = match (active, thread.unread > 0) {
        (true, true) => "thread on unread",
        (true, false) => "thread on",
        (false, true) => "thread unread",
        (false, false) => "thread",
    };
    let av_wrap_cls = if thread.group {
        "row-avatar is-group"
    } else if thread.cloud {
        "row-avatar is-cloud"
    } else {
        "row-avatar"
    };
    let unread_label = if thread.unread > 99 {
        "99+".to_string()
    } else if thread.unread > 5 {
        "5+".to_string()
    } else {
        thread.unread.to_string()
    };
    rsx! {
        button {
            class: "{row_cls}",
            onclick: move |_| {
                let mut ui = ui;
                ui.thread_menu.set(None);
                crate::select_thread(ui, tid_row.clone());
            },
            oncontextmenu: move |e| {
                e.prevent_default();
                e.stop_propagation();
                let mut ui = ui;
                let p = e.client_coordinates();
                ui.thread_mute_sub.set(false);
                ui.thread_menu.set(Some((tid_ctx.clone(), p.x, p.y)));
            },
            span {
                class: "{av_wrap_cls}",
                title: t(lang, "Xem thông tin", "View info"),
                onclick: move |e| {
                    e.stop_propagation();
                    crate::open_thread_profile(ui, tid_avatar.clone());
                },
                if thread.cloud && avatar_src.is_empty() {
                    span { class: "cloud-avatar-badge",
                        Icon { name: "cloud".to_string(), size: 22 }
                    }
                } else if thread.group {
                    GroupAvatar {
                        src: avatar_src,
                        name: thread.name.clone(),
                        size: 44,
                        member_avatars: thread.member_avatars.clone(),
                        member_count: thread.member,
                    }
                } else {
                    Avatar {
                        src: avatar_src,
                        name: thread.name.clone(),
                        size: 44,
                        group: false,
                        oa: thread.oa,
                    }
                }
                if is_online {
                    span { class: "online-dot", title: t(lang, "Đang hoạt động", "Online") }
                } else if thread.oa {
                    span { class: "oa-corner-badge", title: t(lang, "Tài khoản Zalo OA xác thực", "Verified Zalo Official Account"),
                        Icon { name: "check".to_string(), size: 9 }
                    }
                } else if thread.group && !has_group_stack {
                    span { class: "grp-corner-badge", title: t(lang, "Nhóm chat", "Group chat"),
                        Icon { name: "users".to_string(), size: 9 }
                    }
                } else if thread.cloud {
                    span { class: "cloud-corner-badge", title: t(lang, "Cloud của tôi", "My Cloud"),
                        Icon { name: "cloud".to_string(), size: 9 }
                    }
                }
            }
            div { class: "tmeta",
                div { class: "trow",
                    span { class: "tname", "{thread.name}" }
                    if thread.pinned {
                        span { class: "tflag-pin", title: t(lang, "Đã ghim", "Pinned"),
                            Icon { name: "pin".to_string(), size: 11 }
                        }
                    }
                    if let Some(time) = (!time.is_empty()).then_some(time.clone()) {
                        span { class: "ttime", "{time}" }
                    }
                }
                div { class: "trow tsub-row",
                    for (li, col) in label_colors.iter().enumerate() {
                        span { key: "tlb-{li}", class: "tlabel-dot", style: "background:{col}" }
                    }
                    if let Some(icon) = preview_icon {
                        span { class: "tprev-ico",
                            Icon { name: icon.to_string(), size: 12 }
                        }
                    }
                    span { class: "tlast",
                        if !sender_prefix.is_empty() {
                            span { class: "tlast-sender", "{sender_prefix}" }
                        }
                        EmojiText { text: preview }
                    }
                    if thread.muted {
                        span { class: "tflag", title: t(lang, "Đã tắt thông báo", "Muted"),
                            Icon { name: "mute".to_string(), size: 11 }
                        }
                    }
                    if thread.hidden {
                        span { class: "tflag", title: t(lang, "Hội thoại đang ẩn", "Hidden conversation"),
                            Icon { name: "eye-off".to_string(), size: 11 }
                        }
                    }
                    if thread.unread > 0 && !active {
                        span {
                            class: if thread.muted { "badge badge-muted" } else { "badge" },
                            "{unread_label}"
                        }
                    }
                }
                if let Some((ricon, rwho)) = thread.last_reaction.as_ref().filter(|_| thread.unread > 0) {
                    div { class: "trow treact-row",
                        ReactGlyph { code: ricon.clone(), size: 14 }
                        span { class: "treact-who", "{rwho}" }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// View Thùng rác: chỉ tin nhắn đã "Chuyển vào Thùng rác" (chuẩn Zalo gốc —
// hội thoại ẩn KHÔNG hiện ở đây, chỉ tìm qua ô search kèm mật mã; tin đã ẩn
// hiển thị placeholder ngay trên bubble của nó trong khung chat).
// ---------------------------------------------------------------------------

#[component]
fn TrashView(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut fetched = use_signal(|| false);
    use_effect(move || {
        if !*fetched.read() {
            fetched.set(true);
            crate::refresh_hidden_msgs_now(ui);
        }
    });
    let all = ui.threads.read().clone();
    let all_for_name = all.clone();
    let cache = ui.hidden_msgs_cache.read().clone();
    let trashed_msgs: Vec<api::HiddenMsgItem> = cache
        .iter()
        .filter(|x| x.trashed)
        .cloned()
        .collect();
    let hidden_msgs: Vec<api::HiddenMsgItem> = cache
        .iter()
        .filter(|x| x.hidden && !x.trashed)
        .cloned()
        .collect();
    let mut sub_tab = use_signal(|| 0usize); // 0 = Thùng rác, 1 = Tin nhắn ẩn
    let cur_sub = *sub_tab.read();
    let showing = if cur_sub == 0 {
        trashed_msgs.clone()
    } else {
        hidden_msgs.clone()
    };
    let count_lbl = format!(
        "{} {} · {} {}",
        trashed_msgs.len(),
        t(lang, "rác", "trash"),
        hidden_msgs.len(),
        t(lang, "ẩn", "hidden")
    );
    rsx! {
        div { class: "side-head",
            div { class: "brand-row",
                div { class: "side-title",
                    span { class: "side-title-ico",
                        Icon { name: if cur_sub == 0 { "trash".to_string() } else { "eye-off".to_string() }, size: 16 }
                    }
                    div {
                        div { class: "brand",
                            if cur_sub == 0 {
                                {t(lang, "Thùng rác", "Trash")}
                            } else {
                                {t(lang, "Tin nhắn ẩn", "Hidden messages")}
                            }
                        }
                        div { class: "muted tiny", "{count_lbl}" }
                    }
                }
                button {
                    class: "icon-btn",
                    r#type: "button",
                    title: t(lang, "Làm mới danh sách", "Refresh list"),
                    onclick: move |_| crate::refresh_hidden_msgs_now(ui),
                    Icon { name: "refresh".to_string(), size: 14 }
                }
            }
            div { class: "trash-tabs",
                button {
                    class: if cur_sub == 0 { "trash-tab on" } else { "trash-tab" },
                    r#type: "button",
                    onclick: move |_| sub_tab.set(0),
                    "{t(lang, \"Thùng rác\", \"Trash\")} ({trashed_msgs.len()})"
                }
                button {
                    class: if cur_sub == 1 { "trash-tab on" } else { "trash-tab" },
                    r#type: "button",
                    onclick: move |_| sub_tab.set(1),
                    "{t(lang, \"Tin nhắn ẩn\", \"Hidden\")} ({hidden_msgs.len()})"
                }
            }
        }
        div { class: "thread-list",
            if showing.is_empty() {
                div { class: "empty-state",
                    span { class: "empty-ico",
                        Icon { name: if cur_sub == 0 { "trash".to_string() } else { "eye-off".to_string() }, size: 26 }
                    }
                    if cur_sub == 0 {
                        p { {t(lang, "Thùng rác trống", "Trash is empty")} }
                        p { class: "muted tiny", {t(lang, "Chuột phải tin nhắn → Tuỳ chọn khác → Chuyển vào Thùng rác.", "Right-click a message → More options → Move to Trash.")} }
                    } else {
                        p { {t(lang, "Chưa có tin nhắn ẩn", "No hidden messages")} }
                        p { class: "muted tiny", {t(lang, "Chuột phải tin nhắn → Tuỳ chọn khác → Ẩn tin nhắn. File thuộc tin ẩn cũng được bảo vệ riêng tại đây.", "Right-click a message → More options → Hide message. Files from hidden messages are also kept private here.")} }
                    }
                }
            }
            for item in showing {
                {
                    let tname = all_for_name
                        .iter()
                        .find(|x| x.id == item.thread_id)
                        .map(|x| x.name.clone())
                        .unwrap_or_else(|| item.thread_id.clone());
                    let snippet: String = if !item.file_title.is_empty() {
                        format!("[Tệp] {}", item.file_title)
                    } else if item.text.trim().is_empty() {
                        t(lang, "[Nội dung]", "[Content]").to_string()
                    } else {
                        item.text.chars().take(80).collect()
                    };
                    let item_jump = item.clone();
                    let item_restore = item.clone();
                    let file_url = item.file_url.clone();
                    let file_title = item.file_title.clone();
                    let has_file = !file_url.is_empty();
                    let saved_local = ui.saved_files.read().get(&file_url).cloned().unwrap_or_default();
                    let who_fb = if item.sender.is_empty() { tname.clone() } else { item.sender.clone() };
                    let body_fb = if item.text.trim().is_empty() { snippet.clone() } else { item.text.clone() };
                    rsx! {
                        div {
                            key: "hm-{cur_sub}-{item.thread_id}-{item.ts}-{item.msg_id}",
                            class: "trash-msg-row",
                            div { class: "trash-msg-col",
                                button {
                                    class: "trash-msg-main",
                                    r#type: "button",
                                    title: t(lang, "Mở hội thoại và xem tin nhắn", "Open chat and view message"),
                                    onclick: move |_| {
                                        let mut ui = ui;
                                        let mid = item_jump.msg_id.clone();
                                        let cid = item_jump.cli_id.clone();
                                        let ts = item_jump.ts;
                                        let fb = crate::MsgPreviewModalState {
                                            title: if cur_sub == 0 {
                                                t(lang, "Tin trong Thùng rác", "Trashed message").to_string()
                                            } else {
                                                t(lang, "Tin nhắn đã ẩn", "Hidden message").to_string()
                                            },
                                            sender: who_fb.clone(),
                                            body: body_fb.clone(),
                                            url: String::new(),
                                            ts,
                                            hint: t(
                                                lang,
                                                "Bấm Khôi phục để đưa tin nhắn hiển thị trở lại và cuộn tới đúng vị trí trong hội thoại",
                                                "Click Restore to bring this message back and jump to it in chat",
                                            )
                                            .to_string(),
                                            restore_item: Some(item_jump.clone()),
                                        };
                                        if cur_sub == 0 {
                                            // Tin đang trong Thùng rác không nằm trong luồng chat (trashed=1) ->
                                            // mở ngay Modal xem nội dung + nút Khôi phục & tới tin gốc!
                                            ui.msg_preview_modal.set(Some(fb));
                                        } else {
                                            ui.rail_tab.set(0);
                                            crate::select_thread_for_jump(ui, item_jump.thread_id.clone());
                                            spawn(async move {
                                                tokio::time::sleep(std::time::Duration::from_millis(140)).await;
                                                crate::jump_to_with_preview(ui, mid, cid, ts, Some(fb));
                                            });
                                        }
                                    },
                                    div { class: "trash-msg-top",
                                        span { class: "trash-msg-who", "{tname}" }
                                        if cur_sub == 0 {
                                            span { class: "trash-pill red", {t(lang, "Thùng rác", "Trash")} }
                                        } else {
                                            span { class: "trash-pill muted", {t(lang, "Đã ẩn", "Hidden")} }
                                        }
                                    }
                                    div { class: "trash-msg-body", "{snippet}" }
                                    div { class: "muted tiny", "{thread_time(item.ts)}" }
                                }
                                if has_file {
                                    button {
                                        class: "trash-file-chip",
                                        r#type: "button",
                                        title: t(lang, "Tải / mở tệp đính kèm của tin nhắn ẩn", "Download / open attachment"),
                                        onclick: move |_| {
                                            crate::open_or_download_file(
                                                ui,
                                                file_url.clone(),
                                                file_title.clone(),
                                                saved_local.clone(),
                                                true,
                                            );
                                        },
                                        Icon { name: if !saved_local.is_empty() { "folder".to_string() } else { "download".to_string() }, size: 12 }
                                        span { class: "trash-file-name", "{item.file_title}" }
                                    }
                                }
                            }
                            button {
                                class: "icon-btn",
                                title: t(lang, "Khôi phục tin nhắn", "Restore message"),
                                onclick: move |_| crate::restore_hidden_msg_now(ui, item_restore.clone()),
                                Icon { name: "restore".to_string(), size: 14 }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Trung tâm Thông báo hợp nhất (Nhắc hẹn · Kết bạn · Cuộc gọi · Hoạt động thật)
// ---------------------------------------------------------------------------

#[component]
fn NotificationsView(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut filter = use_signal(|| 0usize); // 0 Tất cả · 1 Nhắc hẹn · 2 Kết bạn · 3 Cuộc gọi · 4 Hoạt động
    let mut mounted = use_signal(|| false);
    use_effect(move || {
        if !*mounted.peek() {
            mounted.set(true);
            crate::load_notifications_now(ui);
        }
    });

    let active_f = *filter.read();
    let loading = *ui.notifs_loading.read();
    let all = ui.notifications.read().clone();
    let seen_ts = *ui.notifs_seen_ts.read();

    let rows: Vec<api::NotificationItem> = all
        .iter()
        .filter(|n| match active_f {
            1 => n.kind == "reminder",
            2 => n.kind == "friend_req" || n.kind == "friend",
            3 => n.kind == "call",
            4 => n.kind == "activity" || n.kind == "unread",
            _ => true,
        })
        .cloned()
        .collect();

    let count_rem = all.iter().filter(|n| n.kind == "reminder").count();
    let count_fr = all
        .iter()
        .filter(|n| n.kind == "friend_req" || n.kind == "friend")
        .count();
    let count_call = all.iter().filter(|n| n.kind == "call").count();

    let chips: [(usize, &str, usize); 5] = [
        (0, t(lang, "Tất cả", "All"), all.len()),
        (1, t(lang, "Nhắc hẹn", "Reminders"), count_rem),
        (2, t(lang, "Kết bạn", "Friends"), count_fr),
        (3, t(lang, "Cuộc gọi", "Calls"), count_call),
        (4, t(lang, "Hoạt động", "Activity"), all.iter().filter(|n| n.kind == "activity" || n.kind == "unread").count()),
    ];
    let notif_count_lbl = format!("{} {}", all.len(), t(lang, "sự kiện gần đây", "recent events"));

    rsx! {
        div { class: "side-head",
            div { class: "brand-row",
                div { class: "side-title",
                    span { class: "side-title-ico", Icon { name: "bell".to_string(), size: 16 } }
                    div {
                        div { class: "brand", {t(lang, "Thông báo", "Notifications")} }
                        div { class: "muted tiny", "{notif_count_lbl}" }
                    }
                }
                div { class: "row",
                    button {
                        class: "icon-btn",
                        r#type: "button",
                        title: t(lang, "Đánh dấu đã xem tất cả", "Mark all as read"),
                        onclick: move |_| {
                            let mut ui = ui;
                            let lang = ui.lang();
                            ui.notifs_seen_ts.set(crate::ui::common::now_ms());
                            crate::toast(ui, t(lang, "Đã đánh dấu đã xem thông báo", "Marked all notifications as read"), false);
                        },
                        Icon { name: "check".to_string(), size: 14 }
                    }
                    button {
                        class: if loading { "icon-btn busy" } else { "icon-btn" },
                        r#type: "button",
                        title: t(lang, "Làm mới thông báo", "Refresh notifications"),
                        disabled: loading,
                        onclick: move |_| crate::load_notifications_now(ui),
                        Icon { name: "refresh".to_string(), size: 14 }
                    }
                }
            }
            div { class: "notif-chips",
                for (idx, lbl, cnt) in chips {
                    button {
                        key: "nf-{idx}",
                        class: if active_f == idx { "chip on" } else { "chip" },
                        r#type: "button",
                        onclick: move |_| filter.set(idx),
                        "{lbl}"
                        if cnt > 0 && idx > 0 {
                            span { class: "notif-chip-cnt", "{cnt}" }
                        }
                    }
                }
            }
        }
        div { class: "thread-list notif-list",
            if loading && rows.is_empty() {
                SkeletonRows { rows: 5usize, variant: "thread".to_string() }
            } else if rows.is_empty() {
                div { class: "empty-state",
                    span { class: "empty-ico", Icon { name: "bell".to_string(), size: 28 } }
                    p {
                        {match active_f {
                            1 => t(lang, "Chưa có nhắc hẹn nào", "No reminders yet"),
                            2 => t(lang, "Chưa có lời mời hoặc hoạt động kết bạn", "No friend requests or updates"),
                            3 => t(lang, "Chưa có lịch sử cuộc gọi gần đây", "No recent call history"),
                            4 => t(lang, "Chưa có bình chọn hay nhắc tên mới", "No new polls or mentions"),
                            _ => t(lang, "Chưa có thông báo mới", "No new notifications"),
                        }}
                    }
                    p { class: "muted tiny", {t(lang, "Nhắc hẹn, lời mời kết bạn, cuộc gọi nhỡ, bình chọn nhóm và tin nhắc tên sẽ tự tổng hợp tại đây.", "Reminders, friend requests, missed calls, group polls, and mentions will appear here.")} }
                }
            } else {
                for item in rows {
                    {
                        let kind_icon = match item.kind.as_str() {
                            "friend_req" | "friend" => "user-plus",
                            "reminder" => "bell",
                            "call" => "phone",
                            "unread" => "message",
                            _ => "info",
                        };
                        let badge_cls = match item.kind.as_str() {
                            "call" if item.missed => "notif-tag danger",
                            "friend_req" => "notif-tag accent",
                            "reminder" => "notif-tag amber",
                            "unread" => "notif-tag accent",
                            _ => "notif-tag",
                        };
                        let badge_lbl = match item.kind.as_str() {
                            "friend_req" => t(lang, "Lời mời", "Request"),
                            "friend" => t(lang, "Bạn mới", "New friend"),
                            "reminder" => t(lang, "Nhắc hẹn", "Reminder"),
                            "call" if item.missed => t(lang, "Gọi nhỡ", "Missed call"),
                            "call" => t(lang, "Cuộc gọi", "Call"),
                            "unread" => t(lang, "Chưa đọc", "Unread"),
                            _ => t(lang, "Hoạt động", "Activity"),
                        };
                        let is_fresh = item.kind == "friend_req"
                            || item.missed
                            || (seen_ts > 0 && item.ts > seen_ts);
                        let when = thread_time(if item.due_ts > 0 { item.due_ts } else { item.ts });
                        let item_click = item.clone();
                        let act_uid_acc = item.action_uid.clone();
                        let act_name_acc = item.thread_name.clone();
                        let act_uid_rej = item.action_uid.clone();
                        rsx! {
                            div {
                                key: "nt-{item.id}",
                                class: if is_fresh { "notif-card fresh" } else { "notif-card" },
                                onclick: move |_| {
                                    let mut ui = ui;
                                    ui.notifs_seen_ts.set(crate::ui::common::now_ms());
                                    if item_click.kind == "friend_req" {
                                        ui.rail_tab.set(1);
                                        ui.contacts_tab.set(2);
                                        crate::load_friend_requests_now(ui);
                                    } else if !item_click.thread_id.is_empty() {
                                        let tid = item_click.thread_id.clone();
                                        let mid = item_click.msg_id.clone();
                                        let cid = item_click.cli_id.clone();
                                        let ts = item_click.ts;
                                        let is_rem = item_click.kind == "reminder";
                                        let has_jump_target = !mid.is_empty() || !cid.is_empty() || ts > 0;
                                        ui.rail_tab.set(0);
                                        if is_rem {
                                            crate::select_thread(ui, tid);
                                            ui.show_info.set(true);
                                            ui.info_tab.set(2);
                                        } else if has_jump_target {
                                            crate::select_thread_for_jump(ui, tid);
                                            let fb = crate::MsgPreviewModalState {
                                                title: item_click.title.clone(),
                                                sender: item_click.thread_name.clone(),
                                                body: item_click.body.clone(),
                                                url: item_click
                                                    .body
                                                    .split_whitespace()
                                                    .find(|w| w.starts_with("http://") || w.starts_with("https://"))
                                                    .unwrap_or("")
                                                    .to_string(),
                                                ts,
                                                hint: t(
                                                    lang,
                                                    "Thông báo nằm ngoài trang lịch sử đã tải của hội thoại",
                                                    "Notification is outside loaded conversation history",
                                                )
                                                .to_string(),
                                                restore_item: None,
                                            };
                                            spawn(async move {
                                                tokio::time::sleep(std::time::Duration::from_millis(140)).await;
                                                crate::jump_to_with_preview(ui, mid, cid, ts, Some(fb));
                                            });
                                        } else {
                                            crate::select_thread(ui, tid);
                                        }
                                    }
                                },
                                div { class: "notif-left",
                                    if !item.avatar.is_empty() || !item.thread_name.is_empty() {
                                        Avatar {
                                            src: item.avatar.clone(),
                                            name: item.thread_name.clone(),
                                            size: 38,
                                            group: false,
                                            oa: false,
                                        }
                                    } else {
                                        span { class: "notif-ico-circle",
                                            Icon { name: kind_icon.to_string(), size: 16 }
                                        }
                                    }
                                    span { class: "notif-kind-dot",
                                        Icon { name: kind_icon.to_string(), size: 10 }
                                    }
                                }
                                div { class: "notif-main",
                                    div { class: "notif-top",
                                        span { class: "{badge_cls}", "{badge_lbl}" }
                                        if !item.thread_name.is_empty() && item.kind != "unread" && item.kind != "friend_req" {
                                            span { class: "notif-who", "{item.thread_name}" }
                                        }
                                        if !when.is_empty() {
                                            span { class: "notif-time", "{when}" }
                                        }
                                    }
                                    div { class: "notif-title", "{item.title}" }
                                    if !item.body.trim().is_empty() {
                                        div { class: "notif-body", "{item.body}" }
                                    }
                                    if item.kind == "friend_req" && !item.action_uid.is_empty() {
                                        div {
                                            class: "notif-actions",
                                            onclick: move |e| e.stop_propagation(),
                                            button {
                                                class: "btn primary small",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    crate::accept_friend_now(ui, act_uid_acc.clone(), act_name_acc.clone());
                                                },
                                                {t(lang, "Đồng ý", "Accept")}
                                            }
                                            button {
                                                class: "btn ghost small",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    crate::reject_friend_now(ui, act_uid_rej.clone());
                                                },
                                                {t(lang, "Từ chối", "Decline")}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(hidden: bool, muted: bool, archived: bool) -> api::Thread {
        api::Thread {
            hidden,
            muted,
            archived,
            ..Default::default()
        }
    }

    #[test]
    fn uu_tien_khac_phan_loai_dung() {
        assert!(!is_other_thread(&thread(false, false, false)));
        // Tắt thông báo KHÔNG đẩy sang Khác — chỉ archived mới vào Khác.
        assert!(!is_other_thread(&thread(false, true, false)));
        assert!(is_other_thread(&thread(false, false, true)));
        assert!(is_other_thread(&thread(true, true, true)));
    }

    #[test]
    fn sidebar_chi_hien_hoi_thoai_co_hoat_dong_hoac_ghim() {
        let idle_friend = api::Thread {
            id: "u1".into(),
            name: "Bạn chưa nhắn".into(),
            ..Default::default()
        };
        assert!(!is_active_conversation(&idle_friend, None));
        assert!(is_active_conversation(&idle_friend, Some("u1")));

        let pinned_only = api::Thread {
            id: "u2".into(),
            pinned: true,
            ..Default::default()
        };
        assert!(is_active_conversation(&pinned_only, None));

        // Dòng ma: có last_ts nhưng nội dung rỗng (không ghim/chưa đọc/cloud/active) → từ chối.
        let phantom = api::Thread {
            id: "u3".into(),
            last_ts: 1700000000000,
            last: "   ".into(),
            ..Default::default()
        };
        assert!(!is_active_conversation(&phantom, None));
        assert!(is_active_conversation(&phantom, Some("u3")));

        let real_msg = api::Thread {
            id: "u3b".into(),
            last_ts: 1700000000000,
            last: "Xin chào".into(),
            ..Default::default()
        };
        assert!(is_active_conversation(&real_msg, None));

        let unread_only = api::Thread {
            id: "u3c".into(),
            unread: 2,
            ..Default::default()
        };
        assert!(is_active_conversation(&unread_only, None));

        let cloud = api::Thread {
            id: "u4".into(),
            cloud: true,
            ..Default::default()
        };
        assert!(is_active_conversation(&cloud, None));
    }

    #[test]
    fn phan_loai_nguoi_la_chinh_xac() {
        let stranger = api::Thread {
            id: "s1".into(),
            last: "Chào bạn".into(),
            ..Default::default()
        };
        assert!(is_stranger_thread(&stranger));

        assert!(!is_stranger_thread(&api::Thread { is_friend: true, ..stranger.clone() }));
        assert!(!is_stranger_thread(&api::Thread { group: true, ..stranger.clone() }));
        assert!(!is_stranger_thread(&api::Thread { oa: true, ..stranger.clone() }));
        assert!(!is_stranger_thread(&api::Thread { cloud: true, ..stranger.clone() }));
        assert!(!is_stranger_thread(&api::Thread { pinned: true, ..stranger.clone() }));
        assert!(!is_stranger_thread(&api::Thread { archived: true, ..stranger.clone() }));
        assert!(!is_stranger_thread(&api::Thread { hidden: true, ..stranger.clone() }));
    }

    #[test]
    fn nhom_nguoi_la_chen_dung_vi_tri_sau_ghim_theo_thoi_gian() {
        let pinned_old = api::Thread {
            id: "p1".into(),
            is_friend: true,
            pinned: true,
            last: "Ghim".into(),
            last_ts: 100,
            ..Default::default()
        };
        let friend_new = api::Thread {
            id: "f1".into(),
            is_friend: true,
            last: "Mới".into(),
            last_ts: 500,
            ..Default::default()
        };
        let stranger_a = api::Thread {
            id: "s1".into(),
            is_friend: false,
            last: "Lạ 1".into(),
            last_ts: 400,
            unread: 2,
            ..Default::default()
        };
        let stranger_b = api::Thread {
            id: "s2".into(),
            is_friend: false,
            last: "Lạ 2".into(),
            last_ts: 250,
            unread: 1,
            ..Default::default()
        };
        let friend_old = api::Thread {
            id: "f2".into(),
            is_friend: true,
            last: "Cũ".into(),
            last_ts: 200,
            ..Default::default()
        };

        let pool = vec![
            pinned_old.clone(),
            friend_new.clone(),
            stranger_a.clone(),
            stranger_b.clone(),
            friend_old.clone(),
        ];

        let entries = build_sidebar_entries(&pool, false, false, false, None);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0], SidebarEntry::Thread(pinned_old.clone()));
        assert_eq!(entries[1], SidebarEntry::Thread(friend_new.clone()));
        assert_eq!(
            entries[2],
            SidebarEntry::StrangersGroup {
                count: 2,
                unread: 3,
                last_ts: 400,
            }
        );
        assert_eq!(entries[3], SidebarEntry::Thread(friend_old.clone()));

        // Chế độ người lạ: chỉ trả về các hội thoại người lạ, sắp xếp last_ts giảm dần.
        let unsorted_pool = vec![
            pinned_old.clone(),
            stranger_b.clone(),
            friend_new.clone(),
            stranger_a.clone(),
        ];
        let stranger_only = build_sidebar_entries(&unsorted_pool, false, true, false, None);
        assert_eq!(
            stranger_only,
            vec![
                SidebarEntry::Thread(stranger_a.clone()),
                SidebarEntry::Thread(stranger_b.clone()),
            ]
        );

        // Khi người lạ mới hơn mọi hội thoại thường, dòng gộp vẫn nằm SAU hội thoại ghim.
        let newest_stranger = api::Thread {
            id: "s3".into(),
            is_friend: false,
            last: "Mới nhất".into(),
            last_ts: 999,
            unread: 1,
            ..Default::default()
        };
        let top_entries = build_sidebar_entries(
            &[pinned_old.clone(), friend_new.clone(), newest_stranger],
            false,
            false,
            false,
            None,
        );
        assert_eq!(top_entries.len(), 3);
        assert_eq!(top_entries[0], SidebarEntry::Thread(pinned_old.clone()));
        assert_eq!(
            top_entries[1],
            SidebarEntry::StrangersGroup {
                count: 1,
                unread: 1,
                last_ts: 999,
            }
        );
        assert_eq!(top_entries[2], SidebarEntry::Thread(friend_new));

        // Chế độ chỉ chưa đọc: trả về trực tiếp các hội thoại chưa đọc (không gộp ẩn người lạ).
        let unread_entries = build_sidebar_entries(&pool, false, false, true, None);
        assert_eq!(
            unread_entries,
            vec![
                SidebarEntry::Thread(stranger_a),
                SidebarEntry::Thread(stranger_b),
            ]
        );
    }

    #[test]
    fn preview_placeholder_co_icon_dung_loai() {
        assert_eq!(preview_parts("[Sticker]"), Some(("sticker", "Sticker")));
        assert_eq!(preview_parts("[Ảnh]"), Some(("image", "Ảnh")));
        assert_eq!(preview_parts(" [GIF] "), Some(("image", "GIF")));
        assert_eq!(preview_parts("[Tệp]"), Some(("file", "Tệp")));
        assert_eq!(preview_parts("[Tin nhắn thoại]"), Some(("mic", "Tin nhắn thoại")));
        assert_eq!(preview_parts("Xin chào"), None);
        assert_eq!(preview_parts(""), None);
    }

    #[test]
    fn muted_strangers_do_not_add_to_stranger_unread_count() {
        let mut s_muted = api::Thread::default();
        s_muted.id = "sm1".into();
        s_muted.is_friend = false;
        s_muted.last = "Hi".into();
        s_muted.last_ts = 200;
        s_muted.unread = 4;
        s_muted.muted = true;

        let mut s_normal = api::Thread::default();
        s_normal.id = "sn1".into();
        s_normal.is_friend = false;
        s_normal.last = "Yo".into();
        s_normal.last_ts = 100;
        s_normal.unread = 2;
        s_normal.muted = false;

        let entries = build_sidebar_entries(&[s_muted, s_normal], false, false, false, None);
        assert!(matches!(
            entries[0],
            SidebarEntry::StrangersGroup {
                count: 2,
                unread: 2,
                last_ts: 200,
            }
        ));
    }
}
